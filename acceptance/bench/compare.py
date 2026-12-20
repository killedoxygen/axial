#!/usr/bin/env python3
"""Compare completed runs of the same workload on the same machine."""
import argparse
from collections import defaultdict
import json
import math
from pathlib import Path
import statistics

# A relative threshold alone makes sub-millisecond variation dominate the result.
# Floors are milliseconds, MiB or CPU milliseconds per second as indicated.
FLOORS = {
    "instances": 1, "detail": 1, "readiness": .25, "install": 100,
    "java_discovery": .5, "runtime": 1, "installation": 1, "natives": 1, "plan": 1,
    "request_to_spawn": 10, "play_to_spawn": 10, "first_title": 50,
    "first_world": 50, "request_to_world": 50, "play_to_world": 50, "launcher_mib": 8,
    "idle_rss_mib": 8, "idle_cpu_ms_per_second": 2,
    "feedback": 1,
}


def read(path):
    identity = None
    samples = defaultdict(list)
    launched, settled, reported = set(), set(), set()
    pending_install = None
    preparation = []
    requests, sessions = {}, {}
    booted, gameplay, idle = set(), set(), set()
    workload = []

    def measurement(key, value):
        if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
            raise ValueError(f"invalid {key} measurement")
        return value

    def add(key, value):
        samples[key].append(measurement(key, value))

    with path.open(encoding="utf-8-sig") as source:
        for line in source:
            row = json.loads(line)
            run = row["profile"], row["case"]
            if not all(run) or (identity and identity != run):
                raise ValueError("mixed or missing machine and workload")
            identity = run
            kind, body = row["kind"], row["response"]
            index = row["index"]
            if kind == "launch_request":
                if (index in requests or not body["intent_key"] or not body["instance_id"]
                    or any(previous["intent_key"] == body["intent_key"] for previous in requests.values())):
                    raise ValueError("invalid or duplicate launch")
                if body.get("world_requested"):
                    if not body.get("world_id") or type(body.get("diagnostics")) is not bool:
                        raise ValueError("missing world or observation mode")
                elif body.get("diagnostics") or body.get("world_id"):
                    raise ValueError("unexpected world settings")
                requests[index] = body
                continue
            if kind == "stop_response_lost":
                if sessions.get(index) != body["session_id"]:
                    raise ValueError("unknown stop")
                continue
            if row["http_status"] != 200 or kind == "unsettled":
                raise ValueError(f"unsuccessful {kind}")
            if kind == "prepare":
                if index != len(preparation) or index > 1 or (index and preparation[-1] is not None):
                    raise ValueError("unexpected preparation attempt")
                if body is not None and (type(body) is not int or not 1 <= body <= 10000):
                    raise ValueError("invalid preparation delay")
                elapsed = measurement(kind, row["elapsed_ms"])
                preparation.append(elapsed if body is None else None)
            elif kind == "enqueue":
                if pending_install:
                    raise ValueError("overlapping installation")
                accepted = body["started_install"]
                pending_install = accepted["operation_id"], accepted["install_id"]
            elif kind == "install":
                if (pending_install != (body["operation_id"], body["install_id"])
                    or body["view_model"]["phase_id"] != "done"
                    or not body["view_model"]["terminal"] or body["view_model"]["failed"]):
                    raise ValueError("unconfirmed installation")
                pending_install = None
                add(kind, row["elapsed_ms"])
            elif kind in ("instances", "detail", "readiness", "feedback"):
                add(kind, row["elapsed_ms"])
            elif kind in ("frame_p95", "tick_p95"):
                raise ValueError("gameplay timing requires a settled session report")
            elif kind in ("launch_admission", "launch_reconciled"):
                if (index not in requests or index in sessions or body["session_id"] in launched
                    or requests[index]["instance_id"] != body["instance_id"]):
                    raise ValueError("admission does not match request")
                sessions[index] = body["session_id"]
                launched.add(body["session_id"])
            elif kind == "boot_observed_not_title_ready":
                if (index in booted or sessions.get(index) != body["session_id"] or body["session_id"] in settled
                        or requests[index]["instance_id"] != body["instance_id"]
                        or body["boot_observed"] is not True or body["process_alive"] is not True):
                    raise ValueError("unconfirmed boot observation")
                booted.add(index)
            elif kind in ("world", "gameplay_sampled"):
                if (index not in booted or index in gameplay or sessions.get(index) != body["session_id"] or body["session_id"] in settled
                        or requests[index]["instance_id"] != body["instance_id"] or not requests[index]["world_requested"]
                        or requests[index]["diagnostics"] != (kind == "gameplay_sampled")
                        or body["runtime_milestone"] != kind or body["process_alive"] is not True):
                    raise ValueError("unconfirmed gameplay observation")
                gameplay.add(index)
            elif kind == "launcher_idle":
                window = requests[index]["idle_seconds"]
                if (index not in gameplay or index in idle or sessions.get(index) != body["session_id"] or body["session_id"] in settled
                        or not requests[index]["world_requested"] or body["window_seconds"] != window
                        or not 1 <= window <= 60 or row["elapsed_ms"] < window * 1000):
                    raise ValueError("unmatched or incomplete idle sample")
                idle.add(index)
                add("idle_cpu_ms_per_second", 1000 * body["cpu_ms"] / row["elapsed_ms"])
                add("idle_rss_mib", body["rss_bytes"] / 2**20)
            elif kind == "settled":
                if (index not in booted or sessions.get(index) != body["session_id"] or body["session_id"] in settled
                    or requests[index]["instance_id"] != body["instance_id"]):
                    raise ValueError("settlement does not match admission")
                if not (body["tree_settled"] and body["output_drained"] and body["view_model"]["terminal"]
                        and body["process_alive"] is False):
                    raise ValueError("incomplete session")
                settled.add(body["session_id"])
            elif kind == "reports":
                session = body["session_id"]
                if sessions.get(index) != session or requests[index]["instance_id"] != body["instance_id"]:
                    raise ValueError("report does not match admission")
                if session not in settled or session in reported or body["outcome"] not in ("exited", "stopped"):
                    raise ValueError("failed, duplicate or unowned report")
                reported.add(session)
                device = body.get("device") or {}
                if requests[index].get("idle_seconds") is not None and index not in idle:
                    raise ValueError("missing idle observation")
                scenario = body["scenario"]
                workload.append((body["version_id"], requests[index].get("immediate", False),
                                requests[index].get("world_id"), requests[index].get("diagnostics", False),
                                requests[index].get("idle_seconds"),
                                scenario["performance_mode"], scenario["requested_memory_mb"],
                                device.get("cpu_threads"), device.get("total_memory_mb")))
                durations = {}
                for stage in body["stages"]:
                    key = stage["stage"]
                    if key not in FLOORS:
                        continue
                    if key in durations or stage["result"] not in ("ok", "observed"):
                        raise ValueError(f"duplicate or failed {key} stage")
                    durations[key] = stage["duration_ms"]
                    add(key, durations[key])
                for metric in ("frame_p95", "tick_p95"):
                    if (value := body.get(metric + "_us")) is not None:
                        if (not requests[index].get("diagnostics") or type(value) is not int
                                or not 1 <= value <= 60_000_000 or "first_world" not in durations):
                            raise ValueError(f"unconfirmed {metric} sample")
                        add(metric, value / 1000)
                    elif requests[index].get("diagnostics"):
                        raise ValueError(f"missing {metric} sample")
                if requests[index].get("world_requested"):
                    if index not in gameplay or "first_world" not in durations:
                        raise ValueError("world observation incomplete")
                    if "first_title" in durations:
                        raise ValueError("direct launch reached the menu")
                if "request_to_spawn" not in durations:
                    raise ValueError("missing process creation")
                if "first_world" in durations:
                    add("request_to_world", durations["request_to_spawn"] + durations["first_world"])
                    if "play_to_spawn" in durations:
                        add("play_to_world", durations["play_to_spawn"] + durations["first_world"])
                memory = (body.get("resource_budget") or {}).get("launcher_process_memory_mb")
                if memory is not None:
                    add("launcher_mib", memory)
    if requests.keys() != sessions.keys() or pending_install or not samples or launched != settled or settled != reported:
        raise ValueError("incomplete run")
    return (identity, workload, bool(preparation)), samples, preparation


def compare(before, after, tolerance):
    machine, reference, first = read(before)
    other, candidate, second = read(after)
    if machine != other:
        raise ValueError("machine or workload changed")
    if first:
        def attempts(values):
            return " then ".join("deferred" if ms is None else f"{ms:.1f} ms" for ms in values)
        print(f"Preparation requests   {attempts(first)} to {attempts(second)}")
    assess(reference, candidate, tolerance)


def assess(reference, candidate, tolerance=.10, *, exploratory=False, paired=False):
    if not reference or reference.keys() != candidate.keys():
        raise ValueError("metric set changed or empty")
    failed, insufficient = [], False
    for key, values in sorted(reference.items()):
        if not values or len(values) != len(candidate[key]):
            raise ValueError(f"sample count changed for {key}")
        if key not in FLOORS and len(values) < 20:
            insufficient = True
        for label, reducer in (("median", statistics.median), ("p95", lambda v: sorted(v)[math.ceil(.95 * len(v)) - 1]),
                               ("worst", max)):
            if label == "p95" and len(values) < 20:
                continue
            if label == "worst" and (len(values) == 1 or not key.endswith("_p100")):
                continue
            previous, current = reducer(values), reducer(candidate[key])
            detail = ""
            if paired and label == "median" and len(values) > 1:
                delta = [b - a for a, b in zip(values, candidate[key])]
                detail = f"  paired median {statistics.median(delta):+.3f}, higher in {sum(d > 0 for d in delta)}"
            print(f"{key:25} {label:6} {previous:10.3f} {current:10.3f}  n={len(values)}{detail}")
            margin = max(FLOORS[key], previous * tolerance) if key in FLOORS else 0
            if current > previous + margin:
                failed.append(f"{key} {label}")
    if exploratory:
        print("UNVERIFIED — exploratory run only")
        return
    if insufficient:
        raise ValueError("gameplay unverified, need at least 20 independent runs per build")
    if failed:
        raise ValueError("possible regression in " + ", ".join(failed))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--tolerance", type=float, default=.10)
    args = parser.parse_args()
    if not 0 <= args.tolerance < 1:
        parser.error("tolerance must be in [0, 1)")
    try:
        compare(args.baseline, args.candidate, args.tolerance)
    except (ValueError, KeyError, TypeError) as error:
        parser.error(str(error))
