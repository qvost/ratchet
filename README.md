# ratchet

Find records that pass a JSON reader and lose fields when the service writes them back.

Build with stable Rust and Cargo. The examples contain synthetic sensor data.

```sh
cargo build --locked
./target/debug/ratchet probe examples/telemetry.json examples/snapshot.json --codec old --read-only
# accepted
./target/debug/ratchet probe examples/telemetry.json examples/snapshot.json --codec old
# 1.4: rewrite discards battery, wakeups
```

Use `--json` to capture the input, discarded keys and resulting object. The command exits with 1 on a decode failure or field loss, 2 on input errors and 3 on unsupported formats. Use `-` for one input on stdin.

The [manifest](examples/telemetry.json) describes two codecs for flat JSON records. A field can be a string, signed 64-bit integer or boolean. `accept` restricts its values. Readers require every field unless marked `optional`. Unknown keys can cause rejection, disappear on rewrite or pass through unchanged. Set `default` on an optional field to fill it on rewrite. Fresh records use the values in `emit` or, if absent, `accept`. Set `write` to `always`, `maybe` or `never` to control whether fresh records include the field.

Run `cargo test --locked` for the CLI checks.

[MIT](LICENSE)
