#!/usr/bin/env python3
"""Measure the running application API; retain each response and timing as JSONL."""
import argparse, datetime, hashlib, http.client, json, pathlib, time, urllib.error, urllib.parse, urllib.request, uuid
from compare import compare, read

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--base", required=True)
parser.add_argument("--output", type=pathlib.Path, required=True)
parser.add_argument("--baseline", type=pathlib.Path, help="Compare the completed run to a matching JSONL run")
parser.add_argument("--samples", type=int, default=40)
parser.add_argument("--instance")
parser.add_argument("--launches", type=int, default=0)
parser.add_argument("--immediate", action="store_true", help="Run one ordinary Play without preparation or list and detail requests")
parser.add_argument("--settle-seconds", type=float, default=15)
parser.add_argument("--profile", default="local", help="Stable physical machine and storage ID")
parser.add_argument("--case", default="repeat", help="Workload and fixture ID, identical across builds")
parser.add_argument("--install", metavar="VERSION", help="Enqueue one installation on this explicit test profile")
parser.add_argument("--world", help="Quick Play an existing save in the specified instance")
parser.add_argument("--diagnostics", action="store_true", help="Require a launcher started with AXIAL_GAMEPLAY_DIAGNOSTICS=1")
parser.add_argument("--launcher-pid", type=int, help="Local API process to sample during gameplay, requires psutil")
parser.add_argument("--idle-seconds", type=float, default=5, help="Quiet gameplay observation interval")
args = parser.parse_args()
if args.diagnostics and not args.world:
    parser.error("--diagnostics requires --world")
milestone = "gameplay_sampled" if args.diagnostics else "world"
lost_response = (OSError, http.client.HTTPException, json.JSONDecodeError, UnicodeError)
launcher = None
if args.launcher_pid is not None:
    if not args.world or args.launcher_pid <= 0 or not 1 <= args.idle_seconds <= 60:
        parser.error("process sampling requires --world, a positive PID and 1..60 seconds")
    import psutil
    launcher = psutil.Process(args.launcher_pid)
if (args.launches or args.world) and not args.instance:
    parser.error("launches and worlds require --instance")
if args.immediate and (args.launches != 1 or args.world or args.install):
    parser.error("--immediate requires one ordinary launch with no install or world")
if args.world and not args.launches:
    parser.error("a world requires at least one launch")
if not 0 <= args.settle_seconds <= 600:
    parser.error("settle time must be between zero and 600 seconds")
if args.baseline and not args.baseline.is_file():
    parser.error("baseline must be a completed run")
if args.output.exists() and args.output.stat().st_size:
    parser.error("use a fresh evidence file for each run")
if not 1 <= args.samples <= 200 or not 0 <= args.launches <= 20:
    parser.error("samples must be 1..200; launches must be 0..20")
args.output.parent.mkdir(parents=True, exist_ok=True)
capability = None

def request(method, path, body=None):
    headers = {"Content-Type": "application/json"}
    if capability:
        headers["x-axial-capability"] = capability
    if path.endswith("transport/bootstrap"):
        headers["Origin"] = args.base
    req = urllib.request.Request(args.base + path,
        data=None if body is None else json.dumps(body).encode(),
        headers=headers, method=method)
    begin = time.perf_counter_ns()
    try:
        with urllib.request.urlopen(req, timeout=180) as response:
            code, raw = response.status, response.read()
    except urllib.error.HTTPError as error:
        code, raw = error.code, error.read()
    elapsed = (time.perf_counter_ns() - begin) / 1e6
    return code, json.loads(raw), elapsed

_, boot, _ = request("POST", "/api/v1/transport/bootstrap", {})
capability = boot["capability"]
with args.output.open("a", buffering=1) as output:
    def record(kind, index, code, body, elapsed):
        value = {"at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "profile": args.profile, "case": args.case,
            "kind": kind, "index": index, "http_status": code,
            "elapsed_ms": elapsed, "response": body}
        output.write(json.dumps(value, separators=(",", ":")) + "\n")
        print(kind, index, code, round(elapsed, 3) if elapsed is not None else "untimed", flush=True)
    if args.install:
        started = time.monotonic()
        # Never replay an enqueue after a lost response. Retain the accepted ID before polling.
        code, result, elapsed = request("POST", "/api/v1/install/queue",
                                        {"kind": "vanilla", "version_id": args.install})
        record("enqueue", 0, code, result, elapsed)
        accepted = result.get("started_install")
        if code != 200 or not accepted:
            raise RuntimeError("installation was not admitted as the active operation")
        install_id = str(uuid.UUID(accepted["install_id"]))
        previous = None
        while time.monotonic() - started < 3600:
            code, status, _ = request("GET", f"/api/v1/install/queue/{install_id}/status")
            if code != 200 or status["install_id"] != install_id or status["operation_id"] != accepted["operation_id"]:
                raise RuntimeError("installation observation lost its original operation")
            view = status["view_model"]
            if view["phase_id"] != previous:
                previous = view["phase_id"]
                record("install_phase", 0, code, status, (time.monotonic() - started) * 1000)
            if view["terminal"]:
                if previous != "done" or view["failed"]:
                    raise RuntimeError("installation did not succeed")
                record("install", 0, code, status, (time.monotonic() - started) * 1000)
                break
            time.sleep(.1)
        else:
            raise RuntimeError("installation remains owned by the queue")
    if args.instance and not args.immediate:
        instance = urllib.parse.quote(args.instance, safe="")
        for attempt in range(2):
            code, delay, elapsed = request("POST", f"/api/v1/launch/prepare/{instance}", {})
            record("prepare", attempt, code, delay, elapsed)
            if code != 200:
                raise RuntimeError("preparation request refused")
            if delay is None:
                break
            if type(delay) is not int or not 1 <= delay <= 10000:
                raise RuntimeError("unexpected preparation retry delay")
            print("Preparation deferred", flush=True)
            if not attempt:
                time.sleep(delay / 1000)
    for index in range(0 if args.immediate else args.samples):
        code, body, elapsed = request("GET", "/api/v1/instances")
        record("instances", index, code, body, elapsed)
        if code != 200:
            raise RuntimeError("instance-list refused; evidence retained")
        if args.instance:
            code, selected, elapsed = request("GET", f"/api/v1/instances/{instance}")
            record("detail", index, code, selected, elapsed)
            if code != 200 or selected.get("id") != args.instance:
                raise RuntimeError("instance detail unavailable")
            if args.world and not selected["launch_action"]["quick_play"]:
                raise RuntimeError("selected instance does not support Quick Play")
    for index in range(args.launches):
        session = None
        intent_key = str(uuid.uuid4())
        record("launch_request", index, 0, {"intent_key": intent_key, "instance_id": args.instance,
            "immediate": args.immediate, "world_requested": bool(args.world),
            "world_id": hashlib.sha256(args.world.encode()).hexdigest() if args.world else None,
            "diagnostics": args.diagnostics, "idle_seconds": args.idle_seconds if launcher else None}, 0)
        reconciled = False

        def session_status():
            code, observed, _ = request("GET", f"/api/v1/launch/{session}/status")
            if code != 200 or observed.get("session_id") != session or observed.get("instance_id") != args.instance:
                raise RuntimeError("session status unavailable or mismatched")
            return observed

        try:
            try:
                launch = {"instance_id": args.instance, "intent_key": intent_key}
                if args.world:
                    launch.update(version_id=selected["version_id"], quick_play={"kind": "world", "name": args.world})
                code, state, elapsed = request("POST", "/api/v1/launch", launch)
            except lost_response:
                deadline = time.monotonic() + 120
                while time.monotonic() < deadline:
                    code, intent, elapsed = request("GET", f"/api/v1/launch/intents/{intent_key}")
                    if code == 200 and intent.get("state") == "accepted":
                        state = intent["session"]
                        session = state["session_id"]
                        reconciled = True
                    record("intent_reconciliation", index, code, intent, elapsed)
                    if reconciled:
                        break
                    if code == 200 and intent.get("state") in ("rejected", "interrupted"):
                        raise RuntimeError("launch intent refused; evidence retained")
                    time.sleep(.25)
                else:
                    raise RuntimeError("launch outcome unknown; retain intent and do not relaunch")
            if code == 200:
                session = state["session_id"]
            record("launch_reconciled" if reconciled else "launch_admission", index, code, state, None if reconciled else elapsed)
            if code != 200:
                raise RuntimeError("launch refused; evidence retained")
            if state["instance_id"] != args.instance:
                raise RuntimeError("unexpected instance in launch admission")
            deadline = time.monotonic() + 120
            while not state.get("boot_observed") and not state.get("view_model", {}).get("terminal"):
                if time.monotonic() >= deadline:
                    raise RuntimeError("startup observation timed out")
                time.sleep(.25)
                state = session_status()
            if not state.get("boot_observed") or not state.get("process_alive"):
                raise RuntimeError("game exited before boot was observed")
            record("boot_observed_not_title_ready", index, 200, state, 0)
            if args.world:
                while state.get("runtime_milestone") != milestone:
                    if (time.monotonic() >= deadline or state["view_model"]["terminal"]
                            or state.get("runtime_milestone") in ("title", "gameplay_sampled")):
                        raise RuntimeError(f"expected {milestone} observation unavailable")
                    time.sleep(.25)
                    state = session_status()
                if state["process_alive"] is not True:
                    raise RuntimeError("game exited before gameplay sampling")
                record(milestone, index, 200, state, 0)
                if launcher:
                    if not state["process_alive"] or not launcher.is_running():
                        raise RuntimeError("game or launcher exited before observation")
                    start = time.monotonic()
                    before = launcher.cpu_times()
                    time.sleep(args.idle_seconds)
                    after = launcher.cpu_times()
                    elapsed = time.monotonic() - start
                    rss = launcher.memory_info().rss
                    state = session_status()
                    if (not launcher.is_running() or not state["process_alive"]
                            or state.get("runtime_milestone") != milestone):
                        raise RuntimeError("game or launcher changed during observation")
                    cpu = (after.user - before.user) + (after.system - before.system)
                    record("launcher_idle", index, 200, {"session_id": session,
                        "window_seconds": args.idle_seconds, "rss_bytes": rss,
                        "cpu_ms": cpu * 1000}, elapsed * 1000)
            else:
                time.sleep(args.settle_seconds)
                if session_status().get("process_alive") is not True:
                    raise RuntimeError("game exited during observation")
        finally:
            if session:
                try:
                    stop = ("owner_stop", index, *request("POST", f"/api/v1/launch/{session}/kill", {}))
                except lost_response:
                    stop = ("stop_response_lost", index, 0, {"session_id": session}, 0)
                deadline = time.monotonic() + 60
                while time.monotonic() < deadline:
                    try:
                        state = session_status()
                    except lost_response:
                        time.sleep(.25)
                        continue
                    if state.get("view_model", {}).get("terminal") and state.get("tree_settled") and state.get("output_drained") and state.get("process_alive") is False:
                        break
                    time.sleep(.25)
                else:
                    record("unsettled", index, 200, state, 0)
                    raise RuntimeError("original owner has not settled; stop further launches")
                record(*stop)
                record("settled", index, 200, state, 0)
                code, reports, elapsed = request("GET", f"/api/v1/launch/reports/{session}")
                record("reports", index, code, reports, elapsed)
                if code != 200 or reports.get("session_id") != session:
                    raise RuntimeError("launch report unavailable or from another session")
                if reports.get("outcome") not in ("exited", "stopped"):
                    raise RuntimeError("game session failed")
                if args.world and any(stage["stage"] == "first_title" for stage in reports["stages"]):
                    raise RuntimeError("direct launch reached the menu")

# Validate only after the final owner and output file have settled.
if args.baseline:
    compare(args.baseline, args.output, .10)
else:
    read(args.output)
