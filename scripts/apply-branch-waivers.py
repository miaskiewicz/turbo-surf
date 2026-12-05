#!/usr/bin/env python3
"""Annotate a source-bound branch audit with reviewed unreachable outcomes.

Usage: apply-branch-waivers.py audit.json annotated.json [--root DIR] [--ledger FILE]

Raw counts, gaps and denominators stay unchanged. Only the added reviewed view
subtracts approved individual outcomes from its eligible denominator.
"""
import argparse
import copy
import hashlib
import json
from pathlib import Path


SCOPES = (("changedBranches", "changedGaps"),
          ("changedFunctionBranches", "changedFunctionGaps"))


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def source(root, relative):
    path = (root / relative).resolve()
    if not path.is_relative_to(root):
        raise ValueError(f"source leaves repository: {relative}")
    return path


def validate_entry(root, entry, files, configuration):
    for key, expected in entry["configuration"].items():
        if configuration.get(key) != expected:
            raise ValueError(f"waiver measurement configuration changed or unknown: {key}")
    path = source(root, entry["path"])
    if digest(path) != entry["sourceSha256"]:
        raise ValueError("waiver source hash changed")
    for dependency in entry["dependencies"]:
        if digest(source(root, dependency["path"])) != dependency["sha256"]:
            raise ValueError(f"waiver dependency changed: {dependency['path']}")
    if entry["outcomeIndex"] not in (0, 1):
        raise ValueError("a waiver must name one outcome")
    file = files[entry["path"]]
    if file["sha256"] != entry["sourceSha256"]:
        raise ValueError("audit source hash does not match waiver")
    text = path.read_text().splitlines()
    if text[entry["span"][0] - 1].strip() != entry["condition"]:
        raise ValueError("waiver condition moved or changed")
    return file


def view(raw, waived):
    total, covered = raw["total"], raw["covered"]
    if waived > total - covered:
        raise ValueError("waiver exceeds uncovered outcomes")
    return {"covered": covered, "waived": waived, "total": total,
            "eligible": total - waived, "uncoveredEligible": total - covered - waived}


def annotate(audit, ledger, root):
    if ledger["schemaVersion"] != 1:
        raise ValueError("unsupported waiver ledger schema")
    result = copy.deepcopy(audit)
    files = {file["path"]: file for file in result["results"]}
    seen, notes = set(), []
    for entry in ledger["entries"]:
        key = (entry["path"], tuple(entry["span"]), entry["outcomeIndex"])
        if key in seen:
            raise ValueError("duplicate waived outcome")
        seen.add(key)
        file = validate_entry(root, entry, files, audit.get("measurementConfiguration", {}))
        applied = []
        for metric, gaps in SCOPES:
            matches = [gap for gap in file[gaps]
                       if [gap[k] for k in ("line", "column", "endLine", "endColumn")]
                       == entry["span"] and gap["function"] == entry["function"]]
            if len(matches) != 1:
                raise ValueError(f"exact waived branch missing or ambiguous in {gaps}")
            counts = matches[0]["counts"]
            index = entry["outcomeIndex"]
            if counts[index] != 0 or counts[1 - index] <= 0:
                raise ValueError("waiver is reachable or its sibling is unexecuted; review again")
            applied.append(metric)
        notes.append({"id": entry["id"], "path": entry["path"],
                      "span": entry["span"], "outcomeIndex": entry["outcomeIndex"],
                      "proof": entry["proof"], "scopes": applied})
    totals = {}
    for metric, _ in SCOPES:
        raw = {key: sum(file[metric][key] for file in files.values())
               for key in ("total", "covered")}
        totals[metric] = view(raw, sum(metric in note["scopes"] for note in notes))
    result["reviewedUnreachableOutcomes"] = {
        "policy": "Raw counts/gaps remain unchanged; waived is never counted as covered.",
        "outcomes": notes, "scopes": totals}
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audit", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--ledger", type=Path)
    args = parser.parse_args()
    root = args.root.resolve()
    ledger = args.ledger or root / "docs/coverage/defensive-branch-waivers.json"
    result = annotate(json.loads(args.audit.read_text()), json.loads(ledger.read_text()), root)
    result["reviewedUnreachableOutcomes"]["inputAuditSha256"] = digest(args.audit)
    args.output.write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
