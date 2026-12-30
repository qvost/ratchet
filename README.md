# ratchet

Check which process to upgrade first and whether you can still roll back after a new write. Ratchet looks for decode failures and silent field loss on rewrite.

## Install and run the demo

Use stable Rust and Cargo. Python 3 runs the generated tests. The CLI itself needs no Python runtime.

```sh
git clone https://github.com/qvost/ratchet.git
cd ratchet
cargo install --locked --path .
ratchet --help
./examples/demo.sh
```

The demo checks three synthetic deployments and runs the generated serializers. To try individual commands without installing the binary, run these commands from the checkout.

```sh
cargo build --locked
./target/debug/ratchet check examples/safe.json
./target/debug/ratchet check examples/telemetry.json
# Unsafe during rollback. Stage 2 lets the collector persist two new fields.
./target/debug/ratchet check examples/blocked.json --json
# Unsafe during upgrade. The old worker rejects a new status.

./target/debug/ratchet probe examples/telemetry.json examples/snapshot.json --codec old --read-only
# accepted
./target/debug/ratchet probe examples/telemetry.json examples/snapshot.json --codec old
# 1.4: rewrite discards battery, wakeups
```

Use `--json` to capture the input, discarded keys and resulting object. The command exits with 1 on a decode failure or field loss, 2 on input errors and 3 on unsupported formats or exhausted search limits. Use `-` for one input on stdin.

`check` searches for one order that works with arbitrary traffic at every stage. All processes start on the old version. Upgrade them one at a time, respecting each process's `after` dependencies. Every process can perform its declared operations on the same stream. Fresh writes append records. Rewrites decode and reserialize without editing business values. Any retained record can remain available indefinitely, including the records in `retained`. The checker also models traffic at every step of a reverse-order rollback after each upgrade. A plan covers that order only.

Use `--rollback none` to permit a forward-only plan. The report still identifies the first stage where rollback can fail. Stage 0 is the original deployment. A single incompatible record suffices, even after the process that wrote it rolls back.

At that boundary, `records_at_risk` counts distinct reachable records that can cause a decode failure or lose fields at any reverse stage, including after another rewrite. The telemetry example has one risky record out of three. These are model variants. Actual traffic frequencies and the number of stored rows are unknown.

The JSON `counterexample` minimizes the number of process changes and data operations in the failing phase. An initial retained record costs zero steps. For upgrade failures the search covers all dependency-respecting orders. For rollback failures it covers reversals from any forward-safe prefix. This can give a shorter example than the `rollback_boundary.witness` for the specific plan shown.

To replay a saved failure, run these commands from the checkout after building. The first command exits with 1 for this example.

```sh
./target/debug/ratchet check examples/telemetry.json --json > target/failure.json
./target/debug/ratchet replay examples/telemetry.json target/failure.json
```

`replay` checks the deployment order, operations, intermediate records and final fault directly. Use `--boundary` for the selected plan's rollback trace. Exit 0 means the failure reproduced, 1 means the final outcome changed and 2 means the trace is invalid or no longer executable. Run a fresh `check` to assess a fix.

`bounded_safe` covers the declared writer domains, retained records and codec behavior only. Ratchet stops with `inconclusive` if it would exceed `--max-records` (4096), `--max-stages` (20000), 10 million record checks or a 16 MiB compiled data budget. It does not model field meaning, business edits, in-flight requests, joins, deletion or expiry.

The [manifest](examples/telemetry.json) describes two codecs for flat JSON records. A field can be a string, signed 64-bit integer or boolean. `accept` restricts its values. Readers require every field unless marked `optional`. Unknown keys can cause rejection, disappear on rewrite or pass through unchanged. Set `default` on an optional field to fill it on rewrite. Fresh records use the values in `emit` or, if absent, `accept`. Set `write` to `always`, `maybe` or `never` to control whether fresh records include the field.

## Prepare a rollback adapter

The adapter uses the old schema with `unknown: "preserve"`. It keeps the old type checks, allowed values, defaults and fresh writes. Check the two waves together, then generate standalone Python 3 serializers and tests in a new directory.

```sh
./target/debug/ratchet check examples/telemetry.json --rollback bridge
./target/debug/ratchet generate examples/telemetry.json --out target/bridge
python3 -B target/bridge/test_codecs.py
./target/debug/ratchet check target/bridge/prepare.json
./target/debug/ratchet check target/bridge/rollout.json
```

Complete preparation on **every process** before the second wave. During the second wave, roll back to the adapter only. The original compactor will still lose the new fields. The adapter does not widen allowed values, so the [jobs rollout](examples/blocked.json) still fails. Generation itself makes no safety claim.

`adapter.py` exports `decode(codec, wire)`, `rewrite(codec, wire, changes=None)` and `write(codec, row)`. Use `old`, `bridge` or `new` as the codec. A rewrite accepts the original JSON string and an optional dictionary of known fields to update. Both serializers return JSON strings. Invalid inputs raise `ValueError`.

`fixtures.jsonl` contains Rust predictions for each codec on the compiled records and additional test cases. Run `python3 -B target/bridge/test_codecs.py path/to/your_adapter.py` to compare a trusted module that implements the same functions. A passing suite means the codecs agree with the model, including any predicted field loss. Always run `check` as well. Generated files include the supplied schema and record data.

Run `cargo test --locked` with Python 3 available for the CLI and codec checks.

[MIT](LICENSE)
