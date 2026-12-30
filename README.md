# ratchet

Ratchet checks rolling upgrades against persisted JSON records. It finds a process order that keeps reads and rewrites safe, or prints a counterexample you can replay. By default, you must be able to roll back after every step.

In the [sensor example](examples/telemetry.json), both versions accept the same format number. The collector adds two fields. If you roll back, the original compactor reads the record successfully and deletes both fields on its next rewrite.

```text
$ ratchet check examples/telemetry.json
snapshots  1.4 -> 1.5  (including rollback)
Unsafe during rollback

Forward order
  1. compactor   2 reachable records
  2. collector   3 reachable records
  3. dashboard   3 reachable records
Rollback can fail at stage 2. Last reversible stage 1.
Records at risk on rollback: 1 of 3 distinct reachable records.

Counterexample (6 steps)
  deploy compactor to 1.5
  deploy collector to 1.5
  collector@1.5 writes {"battery":73,"format":1,"sensor":"hall","wakeups":4}
  roll back collector to 1.4
  roll back compactor to 1.4
  compactor@1.4 rewrites {"battery":73,"format":1,"sensor":"hall","wakeups":4}
  rewrite discards battery, wakeups
  result {"format":1,"sensor":"hall"}

3 distinct records, 56 stage evaluations, 302 record checks
```

## Install and run

Use stable Rust and Cargo. The [demo](examples/demo.sh) and generated tests also need Python 3. The CLI runs without Python.

```sh
git clone https://github.com/qvost/ratchet.git
cd ratchet
cargo install --locked --path .
ratchet --help
./examples/demo.sh
```

To skip installation, run `./examples/demo.sh` from the checkout or use `cargo run --locked -- check examples/safe.json`.

| Try | What to look for |
| --- | --- |
| `ratchet check examples/safe.json` | Billing upgrades before checkout. Reverse order works at every stage. |
| `ratchet check examples/blocked.json` | The scheduler must upgrade first. An old worker rejects the new `paused` value. |
| `ratchet check examples/telemetry.json --rollback none` | The forward order works. A single new write can prevent rollback. |
| `ratchet check examples/telemetry.json --rollback bridge` | Prepare an adapter everywhere, then upgrade with the adapter as the rollback target. |

## Describe your deployment

Start with a [complete manifest](examples/safe.json). Use representative values from your codecs and synthetic or redacted retained records. Reports and generated fixtures may contain those values.

```json
{
  "format": 1,
  "stream": "jobs",
  "old": {
    "label": "v1",
    "unknown": "reject",
    "fields": {"status": {"type": "string", "accept": ["queued"]}}
  },
  "new": {
    "label": "v2",
    "unknown": "reject",
    "fields": {"status": {"type": "string", "accept": ["queued", "paused"]}}
  },
  "processes": [
    {"name": "scheduler", "access": ["write"]},
    {"name": "worker", "access": ["read"], "after": ["scheduler"]}
  ],
  "retained": []
}
```

The top-level `format` selects the manifest language. To model a version tag on the wire, declare it in `fields`. All processes share one stream and use the codec for their installed release. Each `access` list can include `read`, `write` and `rewrite`. A rewrite includes decoding. `after` lists processes that must finish upgrading first. Chain these dependencies to check a fixed deployment order.

| Schema setting | Meaning |
| --- | --- |
| `unknown` | `reject` fails the read, `drop` ignores extra keys and loses them on rewrite, `preserve` carries them through. |
| `type` | `string`, `boolean` or a signed 64-bit `integer`. Keys must be unique. Records are flat and exclude nulls. |
| `accept` | Optional list of allowed values. Omit it for any value of the declared type. |
| `optional` | Set to `true` to allow a missing key on read. The default is `false`. |
| `emit` | Each fresh write chooses one value per field. Omit to use `accept`. Supply a finite list for every field the writer emits. |
| `write` | Fresh writes include the field `always` by default. Optional fields also allow `maybe` or `never`. With `never`, omit `emit`. |
| `default` | A rewrite adds this value if an optional key is absent. Present values pass through unchanged. |

## Check in CI and replay a failure

`--json` writes one result to stdout. Use `-` for one input on stdin. A command-line usage error prints help on stderr.

| Exit | `check` verdict | Meaning |
| --- | --- | --- |
| 0 | `bounded_safe` | At least one order meets the selected rollback policy within the declared model. |
| 1 | `unsafe` | The baseline fails, every upgrade order fails, or no working forward order meets the rollback requirement. Inspect `failure_phase`. |
| 2 | `invalid` or `error` | Fix the manifest, command arguments or file access. |
| 3 | `unsupported` or `inconclusive` | A feature is outside format 1 or the search exhausted a limit. Keep the deployment blocked. |

Save a failing run as a CI artifact. The first command below exits with 1 on purpose.

```sh
mkdir -p target
ratchet check examples/telemetry.json --json > target/failure.json
ratchet replay examples/telemetry.json target/failure.json
ratchet probe examples/telemetry.json examples/snapshot.json --codec old --read-only
ratchet probe examples/telemetry.json examples/snapshot.json --codec old --json
```

`replay` validates process order, operations, intermediate records and the final fault directly. Exit 0 means the failure reproduced, 1 means the final outcome changed, and 2 means the trace is invalid or no longer executable. Run a fresh `check` to assess a fix. `probe` isolates a single read or rewrite without searching.

## Prepare a rollback adapter

The generated `bridge` codec preserves unknown keys while keeping the old field constraints, defaults and fresh writes. Check both waves, then generate standalone Python serializers and regression fixtures in a new directory.

```sh
ratchet check examples/telemetry.json --rollback bridge
mkdir -p target
ratchet generate examples/telemetry.json --out target/bridge
python3 -B target/bridge/test_codecs.py
ratchet check target/bridge/prepare.json
ratchet check target/bridge/rollout.json
```

Complete preparation on **every process** before the second wave. During the second wave, roll back to the adapter only. The original compactor still loses the new fields. The adapter cannot widen allowed values, so the [jobs rollout](examples/blocked.json) still fails. In bridge mode, JSON contains separate `prepare` and `rollout` reports. Ratchet skips the rollout if preparation fails.

`adapter.py` exports `decode(codec, wire)`, `rewrite(codec, wire, changes=None)` and `write(codec, row)`. Use `old`, `bridge` or `new` as the codec. The serializers return JSON strings. Invalid records raise `ValueError`. For example, after adding `target/bridge` to the Python import path, an old service can update a known field while preserving later additions.

```python
import adapter

wire = '{"format":1,"sensor":"hall","battery":73,"wakeups":4}'
print(adapter.rewrite("bridge", wire, {"sensor": "roof"}))
# {"battery":73,"format":1,"sensor":"roof","wakeups":4}
```

`fixtures.jsonl` contains Rust predictions for the compiled records and additional test cases. Run `python3 -B target/bridge/test_codecs.py path/to/your_adapter.py` to compare a trusted module implementing the same functions. A passing suite means the codecs agree with the model, including predicted field loss. Always run `check` as well.

## What the result covers

Ratchet enumerates the Cartesian product of declared writes and includes the initial `retained` records. At each stage it explores reads, fresh writes and no-op rewrites until no new record can appear. It tracks records individually because operations never join records. A record can survive indefinitely. Each deployment replaces one process atomically. Traffic can run between any two changes, including each step of a reverse-order rollback. The plan covers the displayed order only.

Stage 0 is the original deployment. At the first unsafe stage, `records_at_risk` counts distinct reachable records that can fail during rollback, including after intermediate rewrites. These counts describe model variants. Actual traffic frequencies and stored row counts are unknown. `writes_to_failure` counts successful writes and rewrites in the boundary trace.

The `counterexample` minimizes process changes plus data operations for the diagnosed failure. Initial records cost zero steps. For upgrade failures the search considers every allowed order. For rollback failures it considers reversals from every forward-safe prefix. This can be shorter than the selected order's `rollback_boundary.witness`. Use `replay --boundary` for that trace.

The model excludes business edits, value semantics, joins, expiry, deletion, races inside an operation and in-flight requests across a deployment. A writer sample omitting a real value can hide a failure. Independently combining fields that are correlated in production can introduce impossible records. Model the domains carefully and verify the codecs before relying on a result.

Format 1 allows 16 processes, 64 fields per schema, 128 keys per retained record and 1024 values per list. Names use 1 to 80 ASCII letters, digits, dots, underscores or hyphens. Manifest and probe inputs are limited to 1 MiB and replay reports to 16 MiB. Each wave defaults to `--max-records 4096` and `--max-stages 20000`. The search also stops at 10 million record checks or a 16 MiB compiled data budget. Exact order search can grow factorially. Add real dependencies to reduce the search space.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The tests compare planner results with an explicit breadth-first search for small deployments, run independent Serde round trips and exercise generated Python modules, including a deliberately lossy adapter.

[MIT license](LICENSE)
