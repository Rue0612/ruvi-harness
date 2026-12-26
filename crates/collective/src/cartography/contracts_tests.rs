use super::*;

fn ask() -> ContractsAsk {
    ContractsAsk {
        code: "fn é() {}".to_owned(),
        contracts: vec![AskedContract {
            symbol: "run".to_owned(),
            signature: "fn run()".to_owned(),
        }],
    }
}

fn different(start: u32, end: u32) -> Finding {
    Finding::Good {
        function: true,
        code: CodeState::Different { start, end },
    }
}

#[test]
fn an_answer_has_to_fit_what_was_asked() {
    let answer = |findings| validate(ContractsResult { findings }, &ask());
    assert_eq!(answer(vec![different(0, 10)]), Some(vec![different(0, 10)]));
    let bad = Finding::Bad(BadSignature::NotRust);
    assert_eq!(answer(vec![bad]), Some(vec![bad]));
    for wrong in [
        vec![],
        vec![bad, bad],
        vec![different(0, 11)],
        vec![different(4, 5)],
        vec![different(5, 3)],
        vec![different(3, 3)],
    ] {
        assert_eq!(answer(wrong.clone()), None, "{wrong:?}");
    }
}
