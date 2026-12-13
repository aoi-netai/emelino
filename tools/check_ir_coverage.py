#!/usr/bin/env python3
"""Compare pinned Emela Flow with the owned contract and the frozen coverage ledger."""

import argparse
import hashlib
import json
import re
import subprocess
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ROOT / "docs/reference/legacy-flow"
REPORT = ROOT / "docs/reports/ir-v0.29.1.json"
IR = "crates/emelino-compiler/src/contract/ir.rs"
ADAPTER = "crates/emelino-cli/src/upstream_adapter.rs"
ADAPTER_TEST = "crates/emelino-cli/src/upstream_adapter/tests.rs"
BACKEND = "crates/emelino-compiler/src/backend/"
CLI = "crates/emelino-cli/tests/"
C = "emela_core::"
L = "emela_lir::"

# These nine IDs are the exact difference between the frozen snapshot and v0.27.0.
# --previous-root rechecks the reconstruction against a local v0.27.0 checkout.
ARRAY = {
    C + "Type::Array": ("variant", "tuple"),
    C + "Type::Array.0": ("field", "TypeId"),
    **{C + "Builtin::Array" + name: ("variant", "unit")
       for name in ("Concat", "FromList", "Get", "Set", "Size", "Slice", "ToList")},
}
HEAP = {L + name for name in (
    "Function.borrowed", "Function.drop_kinds", "Function.reuse", "Function.rc_local_bases",
    "DropKind", "DropKind::Block", "DropKind::Generic",
)}
RETIRED = {
    C + "FiberOp::Await": "raw_only",
    C + "FiberOp::Await.exit": "raw_only",
    C + "FiberOp::Interrupt": "raw_only",
    L + "Case.key": "replaced",
}

# New IDs need an explicit implementation and test. Keep the historical test IDs untouched.
GROUPS = {
    "array": (
        set(ARRAY),
        [BACKEND + "emit/features/builtins/arrays.rs#emit"],
        [CLI + "source_arrays.rs#arrays_preserve_values_ownership_and_standard_helpers"],
    ),
    "ascii": (
        {C + "Builtin::StringAscii" + name for name in ("Lower", "Upper")},
        [BACKEND + "emit/features/builtins/string_ascii.rs#emit"],
        [CLI + "source_v029_builtins.rs#ascii_conversion_and_interpolation_are_byte_exact_and_handle_overlapping_views"],
    ),
    "concat": (
        {L + "RuntimeOp::Concat"},
        [BACKEND + "emit/features/runtime.rs#emit_concat"],
        [CLI + "source_v029_builtins.rs#ascii_conversion_and_interpolation_are_byte_exact_and_handle_overlapping_views",
         CLI + "source_v029_builtins.rs#invalid_fused_operands_are_rejected_before_emission"],
    ),
    "array_optimized": (
        {C + "Builtin::Array" + name for name in ("GetOr", "LoadUnchecked", "MapRange")},
        [BACKEND + "lower/values.rs#builtin_type", BACKEND + "emit/features/builtins/arrays.rs#emit"],
        [CLI + "source_v029_builtins.rs#fused_range_and_array_reads_keep_managed_results_and_reclaim_storage",
         CLI + "source_v029_builtins.rs#fused_range_preserves_order_and_eager_default_evaluation",
         CLI + "source_v029_builtins.rs#invalid_fused_operands_are_rejected_before_emission"],
    ),
    "queue": (
        {C + "FiberOp::" + name for name in ("Queue", "Offer", "TryOffer", "Take", "QueuePoll", "Size", "Close")},
        [BACKEND + "lower/fibers.rs#value_type", BACKEND + "emit/synchronization.rs#emit",
         BACKEND + "emit/synchronization.rs#emit_suspend"],
        [CLI + "source_synchronization.rs#nonblocking_queue_preserves_order_and_owns_strings_until_drain_or_drop",
         CLI + "source_synchronization.rs#queue_waits_close_and_direct_delivery",
         CLI + "source_synchronization.rs#interrupted_offers_and_takes_leave_no_waiters_or_payloads"],
    ),
    "semaphore": (
        {C + "FiberOp::" + name for name in ("Semaphore", "Acquire", "TryAcquire", "Release", "Available")},
        [BACKEND + "lower/fibers.rs#value_type", BACKEND + "emit/synchronization.rs#emit",
         BACKEND + "emit/synchronization.rs#emit_suspend"],
        [CLI + "source_synchronization.rs#permit_count_and_release_on_success_or_failure",
         CLI + "source_synchronization.rs#cancelling_a_large_permit_request_unblocks_the_next_waiter"],
    ),
    "background": (
        {C + "FiberOp::Scope.background"},
        [BACKEND + "lower/fibers.rs#value_type", BACKEND + "emit/features/fibers/scope.rs#emit_suspend"],
        [CLI + "source_tasks.rs#background_drains_children_started_after_the_body_and_reports_failures",
         CLI + "source_tasks.rs#raw_background_keeps_the_first_task_failure_while_the_body_releases",
         CLI + "source_tasks.rs#interrupting_a_waiting_background_cancels_its_tasks_without_on_failure"],
    ),
    "effect_metadata": (
        {C + "EffectDef.display", C + "FnType.uses"},
        [ADAPTER + "#adapt_effect_def", ADAPTER + "#adapt_fn_type", BACKEND + "lower/effects.rs#normalize"],
        [ADAPTER_TEST + "#effect_display_and_function_uses_survive_saved_input",
         "crates/emelino-compiler/tests/backend_input.rs#substituted_callback_fields_keep_evidence_and_match_the_projected_abi",
         CLI + "array_map_optimization.rs#total_scalar_maps_use_one_output_allocation_and_keep_unknown_callbacks_ordered"],
    ),
    "switch": (
        {L + "Case.keys", L + "Case.key"},
        [BACKEND + "emit/features/statements/switch.rs#emit_switch",
         BACKEND + "plan/operations/statements/switch.rs#lower"],
        [ADAPTER_TEST + "#multiple_case_keys_survive_saved_input_and_share_one_body",
         BACKEND + "lower/p7_switch_frame_tests.rs#literal_i32_and_i64_switches_resume_into_cases_and_default"],
    ),
    "heap_metadata": (
        HEAP, [ADAPTER + "#adapt_function"],
        [ADAPTER_TEST + "#raw_flow_rejects_heap_ownership_metadata"],
    ),
    "legacy_fiber": (
        {key for key in RETIRED if RETIRED[key] == "raw_only"},
        [BACKEND + "emit/features/fibers/await.rs#emit_suspend",
         BACKEND + "emit/features/fibers/interrupt.rs#emit_suspend"],
        [BACKEND + "lower/fiber_tests.rs#interruption_waits_for_nested_suspending_cleanup_before_await_reports_its_cause",
         BACKEND + "lower/p7_contract_tests.rs#structured_waits_require_suspending_callers_except_immediate_deferred_reads"],
    ),
}

# Legacy role "reject" describes an old observation. Record today's boundary separately.
BOUNDARY = {
    "stage": ([ADAPTER + "#adapt"], [ADAPTER_TEST + "#later_ir_stages_are_rejected_before_backend_lowering"]),
    "raw_handler": ([BACKEND + "lower.rs#validate_sequence"],
                    [BACKEND + "lower/p7_contract_tests.rs#local_failure_handlers_are_validated_and_normalized_in_sync_and_suspend_calls"]),
    "source_builtin": ([BACKEND + "lower/values.rs#builtin_type"],
                       [BACKEND + "lower/source_builtin_tests.rs#rejects_all_eight_residual_source_builtins_before_emission"]),
    "heap_runtime": ([BACKEND + "lower/values.rs#value_type"],
                     [BACKEND + "lower/p7_input_tests.rs#residual_heap_runtime_operations_are_rejected_in_native_and_suspending_input"]),
    "heap_input": ([BACKEND + "lower.rs#validate_sequence", BACKEND + "lower/values.rs#value_type"],
                   [BACKEND + "lower/p7_contract_tests.rs#unwind_environment_values_and_refcount_statements_are_rejected_as_input"]),
    "landing": ([BACKEND + "lower.rs#validate_sequence"],
                [BACKEND + "lower/p7_input_tests.rs#explicit_defect_and_suspension_landing_edges_are_rejected_before_planning"]),
}


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def cargo(*args):
    return subprocess.check_output(["cargo", *args], cwd=ROOT, text=True)


def upstream():
    meta = json.loads(cargo("metadata", "--offline", "--locked", "--format-version", "1"))
    minimal = (ROOT / "crates/emelino-compiler/src/minimal.rs").read_text(encoding="utf-8")
    revision = re.search(r'pub const UPSTREAM_REVISION: &str = "([a-f0-9]{40})";', minimal)
    require(revision, "Cannot identify UPSTREAM_REVISION")
    revision = revision[1]
    source = f"git+https://github.com/emela-lang/emela.git?rev={revision}#{revision}"
    roots = set()
    for name in ("emela-syntax", "emela-resolve", "emela-types", "emela-core", "emela-lir"):
        found = [p for p in meta["packages"] if p["name"] == name]
        require(len(found) == 1 and found[0]["version"] == "0.29.1" and found[0]["source"] == source,
                f"Unexpected release or revision for {name}")
        roots.add(Path(found[0]["manifest_path"]).parents[2])
    require(len(roots) == 1, "Emela packages came from different checkouts")
    return roots.pop(), revision


def signature(item):
    # Historical declarations were written with quote's token spacing.
    text = item["declaration"].replace(" ", "")
    kind = item["kind"]
    if kind == "type_alias":
        return text.split("=", 1)[1].rstrip(";")
    if kind == "field":
        return text if item["id"].split(".")[-1].isdigit() else text.split(":", 1)[1]
    if kind == "enum":
        return ""
    if kind == "struct":
        text = text.split("pubstruct", 1)[1]
    return "named" if "{" in text else "tuple" if "(" in text else "unit"


def check_ledger_references(ledger):
    """Check Rust names even for tests registered through a macro."""
    files = {}

    def visit(row):
        if isinstance(row, list):
            for item in row:
                visit(item)
        if not isinstance(row, dict):
            return
        path = row.get("path", "")
        symbol = row.get("symbol")
        if path.endswith(".rs") and isinstance(symbol, str):
            if path not in files:
                files[path] = (ROOT / path).read_text()
            name = symbol.split("::")[-1]
            require(name in files[path], f"Missing ledger reference {path}#{symbol}")
        for item in row.values():
            visit(item)

    visit(ledger)


def historical():
    provenance = LEGACY / "provenance.json"
    require(digest(provenance) == "96304d87fe5871c6e804c8bbcca7881bb4bfe8c0e445ce2be16d77f8c72bad48",
            "Frozen provenance changed")
    for info in read(provenance)["files"]:
        require(digest(LEGACY / info["path"]) == info["stored_sha256"], f"Changed snapshot {info['path']}")
    definitions = read(LEGACY / "flow-ir-inventory.json")
    records = read(LEGACY / "flow-backend-inventory.json")["records"]
    coverage = read(ROOT / "docs/compiler-coverage.json")
    check_ledger_references(coverage)
    ledger = coverage["records"]
    items = {i["id"]: (i["kind"], signature(i)) for i in definitions["items"]}
    roles = {i["id"]: i for i in ledger}
    observed = {i["id"]: i for i in records}
    require(len(items) == len(roles) == len(observed) == len(ledger) == len(records) == 428
            and items.keys() == roles.keys() == observed.keys(), "Fixed definition keys changed")
    for item in definitions["items"]:
        key = item["id"]
        require(item["definition_sha256"] == observed[key]["observed_definition_sha256"]
                and roles[key]["legacy_role"] == observed[key]["role"], f"Stale observation {key}")
    return definitions["scope"], items, roles


def extract(paths):
    files = {path: {} for path in paths}
    output = cargo("run", "--quiet", "--offline", "--locked",
                   "--manifest-path", "tools/ir-inventory/Cargo.toml",
                   "--target-dir", "target/ir-inventory", "--", *paths)
    for line in output.splitlines():
        index, key, kind, value = line.split("\t", 3)
        path = paths[int(index)]
        require(key not in files[path], f"Duplicate Rust item {key} in {path}")
        # Keep word boundaries, e.g. the space in &'static str.
        files[path][key] = kind, re.sub(r"(?<!\w) +| +(?!\w)", "", value)
    return files


def inventory(scope, files, root):
    result = {}
    for spec in scope:
        for name, signature in files[root / spec["path"]].items():
            if signature[0] in ("fn", "test"):
                continue
            if spec["include"] and re.split(r"::|\.", name)[0] not in spec["include"]:
                continue
            key = spec["namespace"] + "::" + name
            require(key not in result, f"Duplicate inventory key {key}")
            result[key] = signature
    return result


def compare(previous_root, previous):
    release = read(ROOT / "docs/reports/compiler-v0.27.0.json")
    if previous_root:
        revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=previous_root, text=True)
        require(revision.strip() == release["upstream_revision"], "Expected a v0.27.0 checkout")
        scope = read(LEGACY / "flow-ir-inventory.json")["scope"]
        paths = [previous_root / spec["path"] for spec in scope]
        actual = inventory(scope, extract(paths), previous_root)
        require(actual == previous, "Reconstructed v0.27.0 inventory differs from the checkout")
    return release["upstream_revision"]


def disposition(key):
    if key in HEAP:
        return "reject_metadata", "heap_metadata"
    if key == L + "Module.stage" or key.startswith(L + "Stage"):
        rejected = key.startswith(L + "Stage::") and key != L + "Stage::Flow"
        return ("reject_stage" if rejected else "require_flow"), "stage"
    if key.startswith(L + "OnFail::Handle"):
        return "normalize_raw", "raw_handler"
    if key in {L + "Stmt::Let.on_defect", L + "Stmt::Let.on_suspend"} or key.startswith(L + "Suspend"):
        return "reject_if_present", "landing"
    if key == L + "Function.env":
        return "reject_if_present", "heap_input"
    if key == L + "Function.defects":
        return "reject_if_true", "heap_metadata"
    if key in {C + "Builtin::" + name for name in (
            "AssertFail", "Dbg", "DebugPrint", "Inspect", "Panic", "ShowNested", "ShowString", "Todo")}:
        return "reject_residual", "source_builtin"
    if key in {L + "RuntimeOp::" + name for name in (
            "Defect", "DefectAt", "DefectResume", "DefectTake", "Yield", "YieldPerform")}:
        return "reject_residual", "heap_runtime"
    if key.split(".")[0] in {L + name for name in (
            "Term::Unwind", "Stmt::Dup", "Stmt::Drop", "Value::EnvGet", "Value::MakeClosure")}:
        return "reject_residual", "heap_input"
    if key in {L + "Term::Defect.1", C + "FiberOp::CauseRaise.fails"}:
        return "omitted", None
    group = next((g for g, (ids, _, _) in GROUPS.items() if key in ids), None)
    return "project", group


def project(key, signature, owned, adapter):
    name = key.split("::", 1)[1]
    base = re.split(r"::|\.", name)[0]
    kind, shape = signature
    method = "adapt_" + re.sub(r"(?<!^)([A-Z])", r"_\1", base).lower()
    if kind == "type_alias":
        method = "id"
    elif base in ("Stage", "Module"):
        method = "adapt"
    elif base == "DropKind":
        method = "adapt_function"
    require(method in adapter, f"{key} has no adapter method {method}")
    body = adapter[method][1]
    target = name.replace("Module", "Program", 1) if base == "Module" else name

    if base == "Stage" or name == "Module.stage":
        require("source.stage!=emela_lir::Stage::Flow" in body, "Missing raw-Flow check")
        return method, None
    if key in HEAP:
        member = name.split(".")[-1] if base == "Function" else "drop_kinds"
        require(f"!source.{member}.is_empty()" in body, f"No metadata guard for {key}")
        return method, None
    if name in ("Term::Defect.1", "FiberOp::CauseRaise.fails", "Function.defects"):
        token = {"Term::Defect.1": "Term::Defect(value0,_)", "FiberOp::CauseRaise.fails": "CauseRaise{..}",
                 "Function.defects": "source.defects"}[name]
        require(token in body, f"Review omitted field {name}")
        return method, None

    expected = {
        "Module.core": "Definitions",
        "EffectDef.display": "Option<String>",
        "FiberOp::CauseRaise": "unit",
    }.get(name, shape)
    require(owned.get(target) == (kind, expected),
            f"{key} expects {target} {(kind, expected)}, got {owned.get(target)}")
    if kind == "variant":
        # Compare source/target pairs in the same match arm, including tuple variants.
        arm = re.escape(key) + r"(?!\w)[^=]*=>\{?d::" + re.escape(target) + r"(?!\w)"
        require(re.search(arm, body), f"Missing explicit projection {key} -> {target}")
    if kind == "field":
        member = name.split(".")[-1]
        if not member.isdigit():
            require(re.search(r"\b" + member + r"\b", body), f"{method} does not mention {key}")
    return method, target


def audit(previous_root):
    root, revision = upstream()
    coverage = read(ROOT / "docs/compiler-coverage.json")
    require(coverage["upstream_revision"] == revision and
            coverage["current_release_migration"]["to_upstream_revision"] == revision,
            "Coverage ledger points to another release")
    scope, legacy, ledger = historical()
    previous = legacy | ARRAY
    before = compare(previous_root, previous)
    refs = {name: (impl, tests) for name, (_, impl, tests) in GROUPS.items()} | BOUNDARY
    paths = {ROOT / ref.split("#")[0] for lists in refs.values() for lst in lists for ref in lst}
    paths.update([ROOT / IR, ROOT / ADAPTER, *(root / spec["path"] for spec in scope)])
    files = extract(sorted(paths))
    for group, (impl, tests) in refs.items():
        for kind, symbols in [("fn", impl), ("test", tests)]:
            for reference in symbols:
                path, symbol = reference.split("#")
                require(files[ROOT / path].get(symbol, (None,))[0] == kind,
                        f"{group} references a missing {kind}: {reference}")

    current = inventory(scope, files, root)
    owned = {k: v for k, v in files[ROOT / IR].items() if v[0] not in ("fn", "test")}
    adapter = files[ROOT / ADAPTER]
    require(previous.keys() - current.keys() == RETIRED.keys(), "Review retired IDs")
    groups = [key for ids, _, _ in GROUPS.values() for key in ids]
    changes = current.keys() ^ legacy.keys()
    require(set(groups) == changes and len(groups) == len(changes),
            f"New, retired or duplicated IDs need review: {set(groups) ^ changes}")

    records = []
    used = set()
    for key, (kind, shape) in current.items():
        require(key not in previous or previous[key] == (kind, shape), f"Review changed signature: {key}")
        method, target = project(key, (kind, shape), owned, adapter)
        row = ledger.get(key, {})
        mode, group = disposition(key)
        record = {"id": key, "kind": kind, "signature": shape, "target": target,
                  "adapter": method, "handling": mode}
        if target:
            require(target not in used, f"Duplicate target {target}")
            used.add(target)
            if owned[target][1] != shape:
                record["target_signature"] = owned[target][1]
        if key in legacy:
            record["legacy_scope"] = row["source_scope"]
            record["legacy_role"] = row["legacy_role"]
        else:
            record["added_since"] = "legacy" if key in ARRAY else "v0.27.0"
        if group:
            record["evidence"] = group
        records.append(record)
    retired = []
    for key, handling in RETIRED.items():
        name = key.split("::", 1)[1]
        if handling == "raw_only":
            require(owned.get(name) == previous[key], f"Missing raw compatibility: {name}")
            used.add(name)
        else:
            require(name not in owned, f"{name} should be replaced")
        retired.append({"id": key, "kind": previous[key][0], "signature": previous[key][1],
                        "handling": handling, "target": name if handling == "raw_only" else "Case.keys",
                        "evidence": "legacy_fiber" if handling == "raw_only" else "switch"})
    only_owned = [{"id": k, "kind": kind, "signature": shape}
                  for k, (kind, shape) in owned.items() if k not in used]

    return {
        "schema_version": 1, "status": "mapped",
        "upstream_release": "v0.29.1", "upstream_revision": revision,
        "previous_release": "v0.27.0", "previous_revision": before,
        "scope": [spec | {"sha256": digest(root / spec["path"])} for spec in scope],
        "legacy_inventory": "docs/reference/legacy-flow/flow-ir-inventory.json",
        "ledger": "docs/compiler-coverage.json",
        "adapter": ADAPTER, "target": IR,
        "counts": {"legacy": len(legacy), "previous": len(previous), "current": len(records),
                   "added_vs_legacy": len(current.keys() - legacy.keys()),
                   "added_vs_previous": len(current.keys() - previous.keys()), "retired": len(retired),
                   "kinds": Counter(r["kind"] for r in records),
                   "handling": Counter(r["handling"] for r in records),
                   "owned": len(owned), "owned_only": len(only_owned)},
        "evidence": {key: {"implementation": impl, "tests": tests} for key, (impl, tests) in refs.items()},
        "records": records, "retired": retired, "owned_only": only_owned,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="Update the current machine-readable report")
    parser.add_argument("--previous-root", type=Path, help="Also compare a local Emela v0.27.0 checkout")
    args = parser.parse_args()
    report = audit(args.previous_root.resolve() if args.previous_root else None)
    if args.write:
        REPORT.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    require(REPORT.exists() and read(REPORT) == report, f"Stale {REPORT.name}. Review and run with --write.")
    print(json.dumps(report["counts"]))


if __name__ == "__main__":
    main()
