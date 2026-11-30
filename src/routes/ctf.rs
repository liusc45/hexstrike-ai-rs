use std::collections::{HashMap, HashSet};
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::{App, envelope::timestamp_now, error::ApiError, pyfmt::py_truthy, tools::run};

type Reply = Result<(u16, Value), ApiError>;

pub async fn handle(app: &App, rest: &str, _query: &str, body: &Value) -> Reply {
    match rest {
        "create-challenge-workflow" => create_challenge_workflow(params(body)?).await,
        "auto-solve-challenge" => auto_solve_challenge(params(body)?).await,
        "team-strategy" => team_strategy(params(body)?).await,
        "cryptography-solver" => cryptography_solver(params(body)?).await,
        "forensics-analyzer" => forensics_analyzer(app, params(body)?).await,
        "suggest-tools" | "binary-analyzer" => {
            Err(ApiError::not_implemented(&format!("/api/ctf/{rest}")))
        }
        _ => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            &format!("No route for /api/ctf/{rest}"),
        )),
    }
}

fn server_error(message: &str) -> ApiError {
    let mut error = ApiError::internal(message);
    error.body.as_object_mut().unwrap().remove("success");
    error
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

fn missing_attr(value: &Value, method: &str) -> ApiError {
    server_error(&format!(
        "'{}' object has no attribute '{method}'",
        type_name(value)
    ))
}

fn params(body: &Value) -> Result<&Value, ApiError> {
    if body.is_null() {
        return Err(server_error(
            "400 Bad Request: The browser (or proxy) sent a request that this server could not understand.",
        ));
    }
    body.is_object()
        .then_some(body)
        .ok_or_else(|| missing_attr(body, "get"))
}

fn constructor_error() -> ApiError {
    server_error("CTFChallenge.__init__() got an unexpected keyword argument 'target'")
}

fn named_challenge(body: &Value) -> Reply {
    if py_truthy(&body["name"]) {
        Err(constructor_error())
    } else {
        Ok((400, json!({"error": "Challenge name is required"})))
    }
}

async fn create_challenge_workflow(body: &Value) -> Reply {
    named_challenge(body)
}

async fn auto_solve_challenge(body: &Value) -> Reply {
    named_challenge(body)
}

async fn team_strategy(body: &Value) -> Reply {
    let challenges = &body["challenges"];
    if !py_truthy(challenges) {
        return Ok((400, json!({"error":"Challenges data is required"})));
    }
    Err(match challenges {
        Value::Array(items) if items[0].is_object() => constructor_error(),
        Value::Array(items) => missing_attr(&items[0], "get"),
        Value::Object(_) | Value::String(_) => server_error("'str' object has no attribute 'get'"),
        _ => server_error(&format!(
            "'{}' object is not iterable",
            type_name(challenges)
        )),
    })
}

fn python_letter(ch: char) -> bool {
    let boundary = UNICODE_15_LETTER_BOUNDARIES.partition_point(|&n| n <= ch as u32);
    boundary % 2 == 1
}

fn uppercase(text: &str) -> String {
    let mut upper = String::with_capacity(text.len());
    for ch in text.chars() {
        let mut mapped = ch.to_uppercase();
        let first = mapped.next().unwrap();
        let other_cased =
            matches!(ch, '\u{345}' | '\u{2170}'..='\u{217f}' | '\u{24d0}'..='\u{24e9}');
        if ch != first
            && !other_cased
            && (!python_letter(ch) || (mapped.len() == 0 && !python_letter(first)))
        {
            upper.push(ch);
        } else {
            upper.push(first);
            upper.extend(mapped);
        }
    }
    upper
}

fn most_frequent(upper: &str) -> Option<(char, usize)> {
    let mut counts = HashMap::new();
    for ch in upper.chars().filter(|&ch| python_letter(ch)) {
        *counts.entry(ch).or_insert(0usize) += 1;
    }
    upper
        .chars()
        .rev()
        .filter_map(|c| counts.get(&c).map(|&n| (c, n)))
        .max_by_key(|&(_, n)| n)
}

async fn cryptography_solver(body: &Value) -> Reply {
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

async fn forensics_analyzer(app: &App, body: &Value) -> Reply {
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

#[rustfmt::skip]
const UNICODE_15_LETTER_BOUNDARIES: &[u32] = &[
    65, 91, 97, 123, 170, 171, 181, 182, 186, 187, 192, 215, 216, 247, 248, 706, 710, 722, 736, 741, 748, 749,
    750, 751, 880, 885, 886, 888, 890, 894, 895, 896, 902, 903, 904, 907, 908, 909, 910, 930, 931, 1014, 1015,
    1154, 1162, 1328, 1329, 1367, 1369, 1370, 1376, 1417, 1488, 1515, 1519, 1523, 1568, 1611, 1646, 1648, 1649,
    1748, 1749, 1750, 1765, 1767, 1774, 1776, 1786, 1789, 1791, 1792, 1808, 1809, 1810, 1840, 1869, 1958, 1969,
    1970, 1994, 2027, 2036, 2038, 2042, 2043, 2048, 2070, 2074, 2075, 2084, 2085, 2088, 2089, 2112, 2137, 2144,
    2155, 2160, 2184, 2185, 2191, 2208, 2250, 2308, 2362, 2365, 2366, 2384, 2385, 2392, 2402, 2417, 2433, 2437,
    2445, 2447, 2449, 2451, 2473, 2474, 2481, 2482, 2483, 2486, 2490, 2493, 2494, 2510, 2511, 2524, 2526, 2527,
    2530, 2544, 2546, 2556, 2557, 2565, 2571, 2575, 2577, 2579, 2601, 2602, 2609, 2610, 2612, 2613, 2615, 2616,
    2618, 2649, 2653, 2654, 2655, 2674, 2677, 2693, 2702, 2703, 2706, 2707, 2729, 2730, 2737, 2738, 2740, 2741,
    2746, 2749, 2750, 2768, 2769, 2784, 2786, 2809, 2810, 2821, 2829, 2831, 2833, 2835, 2857, 2858, 2865, 2866,
    2868, 2869, 2874, 2877, 2878, 2908, 2910, 2911, 2914, 2929, 2930, 2947, 2948, 2949, 2955, 2958, 2961, 2962,
    2966, 2969, 2971, 2972, 2973, 2974, 2976, 2979, 2981, 2984, 2987, 2990, 3002, 3024, 3025, 3077, 3085, 3086,
    3089, 3090, 3113, 3114, 3130, 3133, 3134, 3160, 3163, 3165, 3166, 3168, 3170, 3200, 3201, 3205, 3213, 3214,
    3217, 3218, 3241, 3242, 3252, 3253, 3258, 3261, 3262, 3293, 3295, 3296, 3298, 3313, 3315, 3332, 3341, 3342,
    3345, 3346, 3387, 3389, 3390, 3406, 3407, 3412, 3415, 3423, 3426, 3450, 3456, 3461, 3479, 3482, 3506, 3507,
    3516, 3517, 3518, 3520, 3527, 3585, 3633, 3634, 3636, 3648, 3655, 3713, 3715, 3716, 3717, 3718, 3723, 3724,
    3748, 3749, 3750, 3751, 3761, 3762, 3764, 3773, 3774, 3776, 3781, 3782, 3783, 3804, 3808, 3840, 3841, 3904,
    3912, 3913, 3949, 3976, 3981, 4096, 4139, 4159, 4160, 4176, 4182, 4186, 4190, 4193, 4194, 4197, 4199, 4206,
    4209, 4213, 4226, 4238, 4239, 4256, 4294, 4295, 4296, 4301, 4302, 4304, 4347, 4348, 4681, 4682, 4686, 4688,
    4695, 4696, 4697, 4698, 4702, 4704, 4745, 4746, 4750, 4752, 4785, 4786, 4790, 4792, 4799, 4800, 4801, 4802,
    4806, 4808, 4823, 4824, 4881, 4882, 4886, 4888, 4955, 4992, 5008, 5024, 5110, 5112, 5118, 5121, 5741, 5743,
    5760, 5761, 5787, 5792, 5867, 5873, 5881, 5888, 5906, 5919, 5938, 5952, 5970, 5984, 5997, 5998, 6001, 6016,
    6068, 6103, 6104, 6108, 6109, 6176, 6265, 6272, 6277, 6279, 6313, 6314, 6315, 6320, 6390, 6400, 6431, 6480,
    6510, 6512, 6517, 6528, 6572, 6576, 6602, 6656, 6679, 6688, 6741, 6823, 6824, 6917, 6964, 6981, 6989, 7043,
    7073, 7086, 7088, 7098, 7142, 7168, 7204, 7245, 7248, 7258, 7294, 7296, 7305, 7312, 7355, 7357, 7360, 7401,
    7405, 7406, 7412, 7413, 7415, 7418, 7419, 7424, 7616, 7680, 7958, 7960, 7966, 7968, 8006, 8008, 8014, 8016,
    8024, 8025, 8026, 8027, 8028, 8029, 8030, 8031, 8062, 8064, 8117, 8118, 8125, 8126, 8127, 8130, 8133, 8134,
    8141, 8144, 8148, 8150, 8156, 8160, 8173, 8178, 8181, 8182, 8189, 8305, 8306, 8319, 8320, 8336, 8349, 8450,
    8451, 8455, 8456, 8458, 8468, 8469, 8470, 8473, 8478, 8484, 8485, 8486, 8487, 8488, 8489, 8490, 8494, 8495,
    8506, 8508, 8512, 8517, 8522, 8526, 8527, 8579, 8581, 11264, 11493, 11499, 11503, 11506, 11508, 11520,
    11558, 11559, 11560, 11565, 11566, 11568, 11624, 11631, 11632, 11648, 11671, 11680, 11687, 11688, 11695,
    11696, 11703, 11704, 11711, 11712, 11719, 11720, 11727, 11728, 11735, 11736, 11743, 11823, 11824, 12293,
    12295, 12337, 12342, 12347, 12349, 12353, 12439, 12445, 12448, 12449, 12539, 12540, 12544, 12549, 12592,
    12593, 12687, 12704, 12736, 12784, 12800, 13312, 19904, 19968, 42125, 42192, 42238, 42240, 42509, 42512,
    42528, 42538, 42540, 42560, 42607, 42623, 42654, 42656, 42726, 42775, 42784, 42786, 42889, 42891, 42955,
    42960, 42962, 42963, 42964, 42965, 42970, 42994, 43010, 43011, 43014, 43015, 43019, 43020, 43043, 43072,
    43124, 43138, 43188, 43250, 43256, 43259, 43260, 43261, 43263, 43274, 43302, 43312, 43335, 43360, 43389,
    43396, 43443, 43471, 43472, 43488, 43493, 43494, 43504, 43514, 43519, 43520, 43561, 43584, 43587, 43588,
    43596, 43616, 43639, 43642, 43643, 43646, 43696, 43697, 43698, 43701, 43703, 43705, 43710, 43712, 43713,
    43714, 43715, 43739, 43742, 43744, 43755, 43762, 43765, 43777, 43783, 43785, 43791, 43793, 43799, 43808,
    43815, 43816, 43823, 43824, 43867, 43868, 43882, 43888, 44003, 44032, 55204, 55216, 55239, 55243, 55292,
    63744, 64110, 64112, 64218, 64256, 64263, 64275, 64280, 64285, 64286, 64287, 64297, 64298, 64311, 64312,
    64317, 64318, 64319, 64320, 64322, 64323, 64325, 64326, 64434, 64467, 64830, 64848, 64912, 64914, 64968,
    65008, 65020, 65136, 65141, 65142, 65277, 65313, 65339, 65345, 65371, 65382, 65471, 65474, 65480, 65482,
    65488, 65490, 65496, 65498, 65501, 65536, 65548, 65549, 65575, 65576, 65595, 65596, 65598, 65599, 65614,
    65616, 65630, 65664, 65787, 66176, 66205, 66208, 66257, 66304, 66336, 66349, 66369, 66370, 66378, 66384,
    66422, 66432, 66462, 66464, 66500, 66504, 66512, 66560, 66718, 66736, 66772, 66776, 66812, 66816, 66856,
    66864, 66916, 66928, 66939, 66940, 66955, 66956, 66963, 66964, 66966, 66967, 66978, 66979, 66994, 66995,
    67002, 67003, 67005, 67072, 67383, 67392, 67414, 67424, 67432, 67456, 67462, 67463, 67505, 67506, 67515,
    67584, 67590, 67592, 67593, 67594, 67638, 67639, 67641, 67644, 67645, 67647, 67670, 67680, 67703, 67712,
    67743, 67808, 67827, 67828, 67830, 67840, 67862, 67872, 67898, 67968, 68024, 68030, 68032, 68096, 68097,
    68112, 68116, 68117, 68120, 68121, 68150, 68192, 68221, 68224, 68253, 68288, 68296, 68297, 68325, 68352,
    68406, 68416, 68438, 68448, 68467, 68480, 68498, 68608, 68681, 68736, 68787, 68800, 68851, 68864, 68900,
    69248, 69290, 69296, 69298, 69376, 69405, 69415, 69416, 69424, 69446, 69488, 69506, 69552, 69573, 69600,
    69623, 69635, 69688, 69745, 69747, 69749, 69750, 69763, 69808, 69840, 69865, 69891, 69927, 69956, 69957,
    69959, 69960, 69968, 70003, 70006, 70007, 70019, 70067, 70081, 70085, 70106, 70107, 70108, 70109, 70144,
    70162, 70163, 70188, 70207, 70209, 70272, 70279, 70280, 70281, 70282, 70286, 70287, 70302, 70303, 70313,
    70320, 70367, 70405, 70413, 70415, 70417, 70419, 70441, 70442, 70449, 70450, 70452, 70453, 70458, 70461,
    70462, 70480, 70481, 70493, 70498, 70656, 70709, 70727, 70731, 70751, 70754, 70784, 70832, 70852, 70854,
    70855, 70856, 71040, 71087, 71128, 71132, 71168, 71216, 71236, 71237, 71296, 71339, 71352, 71353, 71424,
    71451, 71488, 71495, 71680, 71724, 71840, 71904, 71935, 71943, 71945, 71946, 71948, 71956, 71957, 71959,
    71960, 71984, 71999, 72000, 72001, 72002, 72096, 72104, 72106, 72145, 72161, 72162, 72163, 72164, 72192,
    72193, 72203, 72243, 72250, 72251, 72272, 72273, 72284, 72330, 72349, 72350, 72368, 72441, 72704, 72713,
    72714, 72751, 72768, 72769, 72818, 72848, 72960, 72967, 72968, 72970, 72971, 73009, 73030, 73031, 73056,
    73062, 73063, 73065, 73066, 73098, 73112, 73113, 73440, 73459, 73474, 73475, 73476, 73489, 73490, 73524,
    73648, 73649, 73728, 74650, 74880, 75076, 77712, 77809, 77824, 78896, 78913, 78919, 82944, 83527, 92160,
    92729, 92736, 92767, 92784, 92863, 92880, 92910, 92928, 92976, 92992, 92996, 93027, 93048, 93053, 93072,
    93760, 93824, 93952, 94027, 94032, 94033, 94099, 94112, 94176, 94178, 94179, 94180, 94208, 100344, 100352,
    101590, 101632, 101641, 110576, 110580, 110581, 110588, 110589, 110591, 110592, 110883, 110898, 110899,
    110928, 110931, 110933, 110934, 110948, 110952, 110960, 111356, 113664, 113771, 113776, 113789, 113792,
    113801, 113808, 113818, 119808, 119893, 119894, 119965, 119966, 119968, 119970, 119971, 119973, 119975,
    119977, 119981, 119982, 119994, 119995, 119996, 119997, 120004, 120005, 120070, 120071, 120075, 120077,
    120085, 120086, 120093, 120094, 120122, 120123, 120127, 120128, 120133, 120134, 120135, 120138, 120145,
    120146, 120486, 120488, 120513, 120514, 120539, 120540, 120571, 120572, 120597, 120598, 120629, 120630,
    120655, 120656, 120687, 120688, 120713, 120714, 120745, 120746, 120771, 120772, 120780, 122624, 122655,
    122661, 122667, 122928, 122990, 123136, 123181, 123191, 123198, 123214, 123215, 123536, 123566, 123584,
    123628, 124112, 124140, 124896, 124903, 124904, 124908, 124909, 124911, 124912, 124927, 124928, 125125,
    125184, 125252, 125259, 125260, 126464, 126468, 126469, 126496, 126497, 126499, 126500, 126501, 126503,
    126504, 126505, 126515, 126516, 126520, 126521, 126522, 126523, 126524, 126530, 126531, 126535, 126536,
    126537, 126538, 126539, 126540, 126541, 126544, 126545, 126547, 126548, 126549, 126551, 126552, 126553,
    126554, 126555, 126556, 126557, 126558, 126559, 126560, 126561, 126563, 126564, 126565, 126567, 126571,
    126572, 126579, 126580, 126584, 126585, 126589, 126590, 126591, 126592, 126602, 126603, 126620, 126625,
    126628, 126629, 126634, 126635, 126652, 131072, 173792, 173824, 177978, 177984, 178206, 178208, 183970,
    183984, 191457, 194560, 195102, 196608, 201547, 201552, 205744,
];
