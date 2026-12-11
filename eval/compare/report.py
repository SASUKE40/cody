"""Compare paired Harbor Terminal-Bench trials. No network or dependencies."""
import argparse
from collections import Counter, defaultdict
from datetime import datetime
import json
from pathlib import Path
from statistics import mean


def trial(path):
    data = json.loads(path.read_text())
    agent = data["agent_info"]["name"]
    task = (data["task_name"], data["task_checksum"])
    result = data.get("agent_result") or {}
    rewards = (data.get("verifier_result") or {}).get("rewards") or {}
    passed = data.get("reward_valid", True) and rewards.get("reward", 0) == 1
    timing = data.get("agent_execution") or {}
    seconds = None
    if timing.get("started_at") and timing.get("finished_at"):
        seconds = (datetime.fromisoformat(timing["finished_at"]) -
                   datetime.fromisoformat(timing["started_at"])).total_seconds()
    tokens = None
    if result.get("n_input_tokens") is not None and result.get("n_output_tokens") is not None:
        tokens = result["n_input_tokens"] + result["n_output_tokens"]
    # Observed tool failure followed by a successful task. Use ATIF flags
    # only, never guess based on substrings in model output.
    trajectory = path.parent / "agent" / "trajectory.json"
    failed_tool = None
    if trajectory.is_file():
        steps = json.loads(trajectory.read_text()).get("steps", [])
        flags = [(r.get("extra") or {}).get("is_error") for step in steps
                 for r in (step.get("observation") or {}).get("results", [])
                 if r.get("source_call_id")]
        if any(isinstance(f, bool) for f in flags):
            failed_tool = any(f is True for f in flags)
    return agent, task, dict(passed=passed, exception=bool(data.get("exception_info")),
                             seconds=seconds, tokens=tokens, cost=result.get("cost_usd"),
                             failed_tool=failed_tool)


def summarize(rows):
    wins = sum(row["passed"] for row in rows)
    errors = [r for r in rows if r["failed_tool"]]
    costs = [r["cost"] for r in rows if r["cost"] is not None]
    report = dict(trials=len(rows), passed=wins, pass_rate=wins / len(rows),
                  exceptions=sum(r["exception"] for r in rows),
                  cost_coverage=len(costs),
                  usd_per_success=sum(costs) / wins if wins and len(costs) == len(rows) else None,
                  tool_error_coverage=sum(r["failed_tool"] is not None for r in rows),
                  trials_with_tool_errors=len(errors),
                  success_after_tool_error=mean(r["passed"] for r in errors) if errors else None)
    for field in ("seconds", "tokens"):
        values = [r[field] for r in rows if r[field] is not None]
        report[field + "_coverage"] = len(values)
        report["mean_" + field] = mean(values) if values else None
    return report


def compare(folder, tasks=30, samples=3):
    counts = defaultdict(Counter)
    results = defaultdict(list)
    for path in folder.glob("*/result.json"):
        agent, task, row = trial(path)
        counts[agent][task] += 1
        results[agent].append(row)
    if (set(counts) != {"cody", "pi"} or counts["cody"] != counts["pi"]
            or len(counts["cody"]) != tasks or set(counts["cody"].values()) != {samples}):
        raise ValueError(f"Expected {tasks} matched tasks with {samples} trials per agent. Check incomplete or mixed jobs.")
    return {agent: summarize(rows) for agent, rows in sorted(results.items())}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--tasks", type=int, default=30)
    parser.add_argument("--samples", type=int, default=3)
    args = parser.parse_args()
    print(json.dumps(compare(args.folder, args.tasks, args.samples), indent=2))
