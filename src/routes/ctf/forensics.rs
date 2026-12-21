use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Value, json};

use super::{
    Reply, missing_attr, type_name,
    unicode::{most_frequent, uppercase},
};
use crate::{App, envelope::timestamp_now, pyfmt::py_truthy, tools::run};

pub(super) async fn cryptography_solver(body: &Value) -> Reply {
    if !py_truthy(&body["cipher_text"]) {
        return Ok((400, json!({"error":"Cipher text is required"})));
    }
    let text = body["cipher_text"]
        .as_str()
        .ok_or_else(|| missing_attr(&body["cipher_text"], "replace"))?;
    let unknown = json!("unknown");
    let kind = body.get("cipher_type").unwrap_or(&unknown);
    let upper = uppercase(text);
    let small_alphabet = upper
        .chars()
        .filter(|&c| c != ' ')
        .collect::<HashSet<_>>()
        .len()
        <= 26;
    let compact = text.replace(' ', "");
    let mut analysis = Vec::<String>::new();
    let mut tools = Vec::new();
    let mut steps = Vec::new();
    if kind == "unknown" {
        let line = compact.strip_suffix('\n').unwrap_or(&compact);
        if !line.is_empty() && line.bytes().all(|b| b.is_ascii_hexdigit()) {
            analysis.push("Possible hexadecimal encoding".into());
            tools.extend(["hex", "xxd"]);
        }
        let base = line.trim_end_matches('=');
        if !base.is_empty()
            && base
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
        {
            analysis.push("Possible Base64 encoding".into());
            tools.push("base64");
        }
        if small_alphabet {
            analysis.push("Possible substitution cipher".into());
            tools.extend(["frequency-analysis", "substitution-solver"]);
        }
    }
    let clean = compact.replace('\n', "");
    if clean.bytes().all(|b| b.is_ascii_hexdigit())
        && let Some(hash) = match clean.len() {
            32 => Some("MD5"),
            40 => Some("SHA1"),
            64 => Some("SHA256"),
            128 => Some("SHA512"),
            _ => None,
        }
    {
        analysis.push(format!("Possible {hash} hash"));
        tools.extend(["hashcat", "john", "hash-identifier"]);
    }
    if matches!(kind.as_str(), Some("substitution" | "caesar" | "vigenere"))
        && let Some((ch, n)) = most_frequent(&upper)
    {
        analysis.push(format!("Most frequent character: {ch} ({n} occurrences)"));
        steps.push("Try substituting most frequent character with 'E'");
    }
    if kind == "caesar" || small_alphabet {
        tools.push("rot13");
        steps.push("Try all ROT values (1-25)");
    }
    let info = match body.get("additional_info") {
        None => String::new(),
        Some(value) => value
            .as_str()
            .ok_or_else(|| missing_attr(value, "lower"))?
            .to_lowercase(),
    };
    if kind == "rsa" || info.contains("rsa") {
        tools.extend(["rsatool", "factordb", "yafu"]);
        steps.extend([
            "Check if modulus can be factored",
            "Look for small public exponent attacks",
            "Check for common modulus attacks",
        ]);
    }
    if kind == "vigenere" || info.contains("vigenere") {
        tools.push("vigenere-solver");
        steps.extend([
            "Perform Kasiski examination for key length",
            "Use index of coincidence analysis",
            "Try common key words",
        ]);
    }
    Ok((
        200,
        json!({"success":true,"timestamp":timestamp_now(),"analysis":{
            "cipher_text":text,"cipher_type":kind,"analysis_results":analysis,"potential_solutions":[],
            "recommended_tools":tools,"next_steps":steps
        }}),
    ))
}

fn file_advice(file_type: &str) -> (&'static [&'static str], &'static [&'static str]) {
    let lower = file_type.to_lowercase();
    if lower.contains("image") {
        (
            &["exiftool", "steghide", "stegsolve", "zsteg"],
            &[
                "Extract EXIF metadata",
                "Check for steganographic content",
                "Analyze color channels separately",
            ],
        )
    } else if lower.contains("audio") {
        (
            &["audacity", "sonic-visualizer", "spectrum-analyzer"],
            &[
                "Analyze audio spectrum",
                "Check for hidden data in audio channels",
                "Look for DTMF tones or morse code",
            ],
        )
    } else if lower.contains("pdf") {
        (
            &["pdfinfo", "pdftotext", "binwalk"],
            &[
                "Extract text and metadata",
                "Check for embedded files",
                "Analyze PDF structure",
            ],
        )
    } else if lower.contains("zip") || lower.contains("archive") {
        (
            &["unzip", "7zip", "binwalk"],
            &[
                "Extract archive contents",
                "Check for password protection",
                "Look for hidden files",
            ],
        )
    } else {
        (&[], &[])
    }
}

async fn tool_output(
    app: &App,
    tool: &str,
    before: &[&str],
    path: &Value,
    after: &[&str],
    seconds: u64,
) -> Result<Option<String>, String> {
    let path = path.as_str().ok_or_else(|| {
        format!(
            "expected str, bytes or os.PathLike object, not {}",
            type_name(path)
        )
    })?;
    if path.contains('\0') {
        return Err("embedded null byte".into());
    }
    let argv = [&[tool][..], before, &[path], after].concat();
    let cmd = argv
        .iter()
        .map(|word| run::quote(word))
        .collect::<Vec<_>>()
        .join(" ");
    let timeout_error = || {
        let repr = argv
            .iter()
            .map(|word| python_repr(word))
            .collect::<Vec<_>>()
            .join(", ");
        format!("Command '[{repr}]' timed out after {seconds} seconds")
    };
    let result = tokio::time::timeout(Duration::from_secs(seconds), run::command(app, &cmd, false))
        .await
        .map_err(|_| timeout_error())?
        .map_err(|error| error.body["error"].as_str().unwrap_or_default().to_string())?;
    if result["error_code"] == "tool_unavailable" {
        return Err(format!("[Errno 2] No such file or directory: '{tool}'"));
    }
    if result["timed_out"] == true {
        return Err(timeout_error());
    }
    Ok((result["return_code"] == 0).then(|| {
        result["stdout"]
            .as_str()
            .unwrap_or_default()
            .replace("\r\n", "\n")
            .replace('\r', "\n")
    }))
}

fn python_repr(word: &str) -> String {
    let quote = if word.contains('\'') && !word.contains('"') {
        '"'
    } else {
        '\''
    };
    let escaped = word
        .replace('\\', "\\\\")
        .replace(quote, &format!("\\{quote}"))
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    format!("{quote}{escaped}{quote}")
}

pub(super) async fn forensics_analyzer(app: &App, body: &Value) -> Reply {
    let path = &body["file_path"];
    if !py_truthy(path) {
        return Ok((400, json!({"error":"File path is required"})));
    }
    let mut file_info = json!({});
    let mut metadata = json!({});
    let mut hidden = Vec::new();
    let mut steg = Vec::new();
    let mut advice = file_advice("");
    match tool_output(app, "file", &[], path, &[], 30).await {
        Ok(Some(output)) => {
            advice = file_advice(&output);
            file_info["type"] = json!(output.trim());
        }
        Err(error) => file_info["error"] = json!(error),
        Ok(None) => {}
    }
    match tool_output(app, "exiftool", &[], path, &[], 30).await {
        Ok(Some(output)) => metadata["exif"] = json!(output),
        Err(error) => metadata["exif_error"] = json!(error),
        Ok(None) => {}
    }
    if body.get("extract_hidden").is_none_or(py_truthy) {
        match tool_output(app, "binwalk", &["-e"], path, &[], 60).await {
            Ok(Some(output)) => hidden.push(json!({"tool":"binwalk","output":output})),
            Err(error) => hidden.push(json!({"tool":"binwalk","error":error})),
            Ok(None) => {}
        }
    }
    if body.get("check_steganography").is_none_or(py_truthy) {
        for (tool, arg, after) in [
            ("steghide", "info", &[][..]),
            ("zsteg", "-a", &[][..]),
            ("outguess", "-r", &["/tmp/outguess_output"][..]),
        ] {
            match tool_output(app, tool, &[arg], path, after, 30).await {
                Ok(Some(output)) if !output.trim().is_empty() => {
                    steg.push(json!({"tool":tool,"output":output}))
                }
                Err(error) => steg.push(json!({"tool":tool,"error":error})),
                _ => {}
            }
        }
    }
    match tool_output(app, "strings", &[], path, &[], 30).await {
        Ok(Some(output)) => {
            let strings: Vec<_> = output
                .lines()
                .filter(|line| {
                    let lower = line.to_lowercase();
                    ["flag", "password", "key", "secret", "http", "ftp"]
                        .iter()
                        .any(|s| lower.contains(s))
                })
                .take(20)
                .map(str::trim)
                .collect();
            if !strings.is_empty() {
                hidden.push(json!({"tool":"strings","interesting_strings":strings}));
            }
        }
        Err(error) => hidden.push(json!({"tool":"strings","error":error})),
        Ok(None) => {}
    }
    Ok((
        200,
        json!({"success":true,"timestamp":timestamp_now(),"analysis":{
            "file_path":path,"analysis_type":body.get("analysis_type").unwrap_or(&json!("comprehensive")),
            "file_info":file_info,"metadata":metadata,"hidden_data":hidden,"steganography_results":steg,
            "recommended_tools":advice.0,"next_steps":advice.1
        }}),
    ))
}
