# rekordbox parity checklist

`checklist.toml` lists every rekordbox 7.3 feature we care about: about 150 items across 21 areas. Each item names the commands, UI wiring and tests that prove it's done. `scripts/parity_check.py` checks them and prints a report.

```bash
python3 scripts/parity_check.py                  # static: commands, UI, tests exist
python3 scripts/parity_check.py --run            # also runs cargo test + bun test
python3 scripts/parity_check.py --area Cues      # one area (repeatable)
python3 scripts/parity_check.py --status missing --area USB
python3 scripts/parity_check.py --json           # machine-readable
python3 scripts/parity_check.py --self-test
```

CI runs the static report on every push and PR (`.github/workflows/parity.yml`). The report appears in the job summary and as an artifact. The job never fails. `--strict` exits 1 when a P0 item isn't done, so you can turn it into a gate later.

## Statuses

| | Status | Meaning |
| --- | --- | --- |
| ✅ | done | Every automatic check passes and every manual check is signed off |
| 🟡 | needs-qa | Automatic checks pass; manual checks aren't signed off yet |
| 🟠 | partial | Some automatic checks pass |
| ❌ | missing | No automatic check passes |
| 📝 | manual | The item has only manual checks (e.g. "on a CDJ-3000"), none signed off |

## Checking an item off

1. Implement the feature using the command names the item proposes. If you pick a different name, edit the item.
2. Add the named test, or rename it in the item to match the test you wrote.
3. Do the item's `manual` steps, then sign them off in `verified`, keyed by the exact manual text:

```toml
verified = { "Export to a stick, load it on a CDJ-3000" = "2026-12-20 hugo" }
```

The runner rejects a `verified` key that doesn't match a manual step.

## Adding items

Copy an existing `[[item]]`. Ids are an area letter plus a number. The runner rejects duplicate ids and unknown keys. If the report lists commands "not covered by any checklist item", a registered command has no item yet: add one or attach the command to an existing item.

Evidence (the `rekordbox` field) points at the audit and research notes in our own words. It never quotes decompiled code.
