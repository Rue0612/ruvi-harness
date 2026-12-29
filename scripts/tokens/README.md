# Where an agent's tokens go

`measure.py` runs the real `claude` through the real Claude driver against a
stand-in for the API on this machine. The answers are scripted, so it needs no
account and costs nothing. `report.py` splits what was sent by kind.

```sh
cargo build --release --locked -p ruvi-harnessd --example token_rig -p ruvi-harness-indexer
python3 scripts/tokens/measure.py \
  --driver ../ruvi-harness-claude-driver/target/release/ruvi-harness-claude-driver \
  --rig target/release/examples/token_rig \
  --indexer target/release/ruvi-harness-indexer
```

It needs `claude` in `PATH`, Python 3, and the commit that `scenarios.json`
pins in this clone. The requests stay in `target/tokens/`. A scenario is a
list of chats in `scenarios.json`; to compare two ways, add one.

**No sandbox.** `token_rig` serves the harness's tools on a throwaway clone in
the temporary directory, unconfined, and refuses any other directory. Only the
tool calls written in `scenarios.json` run, so read a change to that file as
you read a change to a script. No release contains the rig.

## What it can't show

- Whether the answers stay good, or what a model would choose to do. The steps
  are written down, so a tool that a model would use less or more isn't seen.
- Real token counts: a token is 4 bytes of the request's JSON here.
- The real cache: the start that is equal to the request before it in the same
  chat counts as read. Nothing is counted as shared between chats.
- What the model writes itself, its thinking, and images.
- Your own rules from `config.toml`, and a team's messages. A team is three
  chats with fixed tasks.
