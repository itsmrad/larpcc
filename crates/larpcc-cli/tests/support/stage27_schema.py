"""Validate real stage-27 envelopes against the cli-v1 schema and semantics.
Usage: python3 -I stage27_schema.py <docs/contracts dir> <envelopes.json>
Importing validate also re-runs its own fixture checks, which must pass too.
"""
import json
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, sys.argv[1])
import validate  # noqa: E402

with open(sys.argv[2]) as handle:
    envelopes = json.load(handle)
assert envelopes, 'no envelopes captured'
for envelope in envelopes:
    validate.check(envelope, validate.SCHEMA)
    validate.semantic(envelope)
print(f'{len(envelopes)} stage-27 envelopes valid')
