"""Compare real codecs with the cases compiled by ratchet. Run with Python 3."""

import importlib.util
import json
import sys
from pathlib import Path


HERE = Path(__file__).resolve().parent


def observe(module, name, *args):
    operation = getattr(module, name)
    try:
        result = operation(*args)
    except ValueError:
        return None
    # A malformed success response must fail the suite, even on a rejection case.
    if name == "decode":
        return True
    output = json.loads(result)
    if type(output) is not dict:
        raise AssertionError("a successful serializer must return a JSON object")
    return output


def compare(module, case):
    record = case["input"]
    wire = json.dumps(record)
    for codec, expected in case["expected"].items():
        actual = {
            "read": observe(module, "decode", codec, wire) is True,
            "rewrite": observe(module, "rewrite", codec, wire),
            "write": observe(module, "write", codec, record.copy()),
        }
        # Distinguish true from 1 and false from 0 even on Python.
        if json.dumps(actual, sort_keys=True) != json.dumps(expected, sort_keys=True):
            raise AssertionError(f"{codec} on {wire}\nexpected {expected}\nreceived {actual}")


def main():
    path = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE / "adapter.py"
    spec = importlib.util.spec_from_file_location("adapter", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    count = 0
    with (HERE / "fixtures.jsonl").open(encoding="utf-8") as cases:
        for line in cases:
            case = json.loads(line)
            compare(module, case)
            count += 3 * len(case["expected"])
    if not count:
        raise AssertionError("empty fixture set")
    print(f"{count} codec checks passed")


if __name__ == "__main__":
    main()
