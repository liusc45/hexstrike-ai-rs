use hexstrike::{
    capped::Capped,
    tokenize::{Tokenized, tokenize},
};
use proptest::prelude::*;

const HEAD: usize = 524_288;
const CAP: usize = 1_048_576;

fn encode(args: &[String]) -> String {
    args.iter()
        .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
        .collect::<Vec<_>>()
        .join(" ")
}

fn expected_bytes(data: &[u8]) -> Vec<u8> {
    if data.len() <= CAP {
        return data.to_vec();
    }
    let mut out = data[..HEAD].to_vec();
    out.extend_from_slice(format!("\n[... {} bytes elided ...]\n", data.len() - CAP).as_bytes());
    out.extend_from_slice(&data[data.len() - HEAD..]);
    out
}

proptest! {
    #[test]
    fn tokenizer_never_panics(input in ".*") {
        let _ = tokenize(&input);
    }

    #[test]
    fn tokenizer_round_trips_through_single_quotes(
        args in prop::collection::vec("[^\x00]{0,64}", 0..12),
    ) {
        let command = encode(&args);
        prop_assert_eq!(tokenize(&command), Ok(Tokenized::Args(args)));
    }

    #[test]
    fn tokenizer_output_is_a_fixed_point_of_quoting(input in "[^\x00]{0,200}") {
        if let Ok(Tokenized::Args(args)) = tokenize(&input) {
            prop_assert_eq!(tokenize(&encode(&args)), Ok(Tokenized::Args(args)));
        }
    }

    #[test]
    fn unquoted_shell_syntax_never_ends_up_in_the_argument_vector(
        prefix in "[A-Za-z0-9_./-]{0,12}",
        meta in "[|&;<>()$`*?~\\[\\]]",
        suffix in "[A-Za-z0-9_./-]{0,12}",
    ) {
        let command = format!("{prefix}{meta}{suffix}");
        match tokenize(&command) {
            Ok(Tokenized::NeedsShell(_)) => {}
            other => prop_assert_eq!(other, Ok(Tokenized::Args(vec![command.clone()])), "{:?} survived unquoted", meta),
        }
    }

    #[test]
    fn capping_keeps_the_head_and_the_last_tail_exactly(
        data in prop_oneof![
            Just(524_287usize), Just(524_288), Just(524_289), Just(1_048_575), Just(1_048_576), Just(1_048_577),
            0usize..1_300_000,
        ]
        .prop_flat_map(|size| prop::collection::vec(any::<u8>(), size..=size)),
        cuts in prop::collection::vec(0usize..1_400_000, 0..12),
    ) {
        let mut at_once = Capped::default();
        at_once.push(&data);
        let mut piecewise = Capped::default();
        let mut start = 0;
        for cut in cuts {
            let end = (start + cut).min(data.len());
            piecewise.push(&data[start..end]);
            start = end;
        }
        piecewise.push(&data[start..]);
        prop_assert_eq!(at_once.total(), data.len());
        prop_assert_eq!(at_once.truncated(), data.len() > CAP);
        prop_assert_eq!(at_once.to_bytes(), expected_bytes(&data));
        prop_assert_eq!(piecewise.to_bytes(), at_once.to_bytes());
        prop_assert_eq!(piecewise.total(), at_once.total());
    }
}
