# Formal TLA+ Model of Cody

This directory contains a TLA+ specification of Cody and TLC model-checking configurations.

## Files

| File | Description |
| --- | --- |
| `HistoryValidation.tla` | Formal specification of `validate_history` (`src/main.rs`) and structural message-history predicates |
| `HistoryValidationCheck.tla` / `.cfg` | Exhaustive TLC verification of `ValidateHistory` and turn-append preservation over all message sequences up to length 4 |
| `Cody.tla` | End-to-end TLA+ model of Cody's loop, API retries, persistent Python worker, context compaction, ATIF trajectory, and exit behavior |
| `Cody.cfg` | TLC model check (`MaxTurns = 3`, `MaxApiAttempts = 3`, `MaxCallsPerTurn = 2`) |
| `CodyZeroTurns.cfg` | TLC boundary check for `--max-turns 0` |
| `check.sh` | Runs TLC on all configurations |

## Source mapping

| Cody component | Source | Modeled in |
| --- | --- | --- |
| Turn loop, `--max-turns`, stop-reason dispatch, tool execution, `context.json` compaction, `summary.json` | `src/main.rs` | `Cody.tla` (`LoopCheck`, `HandleResponse`, `ExecTools`, `FinalizeTurn`, `Finish`) |
| `validate_history` | `src/main.rs` | `HistoryValidation.tla` (`ValidateHistory`, `ValidateStep`) |
| Messages API client & retry loop (`0..8`, 408/409/429/5xx/transport vs non-retryable errors) | `src/api.rs` | `Cody.tla` (`ApiRetry`, `ApiFail`, `ApiSuccess`) |
| Persistent Python worker (lazy spawn, process-group kill on timeout/disconnect/drop) | `src/python.rs` | `Cody.tla` (`ExecCodeSpawnFail`, `ExecCodeRun`, `Finish`) |
| Python runner (`SystemExit` as `ok=true`, caught `BaseException` as `ok=false`, shared `ns`) | `src/runner.py` | `Cody.tla` (`ExecCodeRun`, `pyProc`, `pyMem`) |
| ATIF trajectory steps, atomic saves, running vs final metrics | `src/atif.rs` | `Cody.tla` (`atifSteps`, `atifSaved`, `atifHasFinal`) |

## Verified properties

### Safety invariants (`Cody.tla`)

- `TypeOK` — type invariant over all state variables.
- `MessagesAlwaysValid` — each request starts and ends with a user message and pairs tool calls with results. A successful run also saves the final assistant reply.
- `ContextPublished` — `context.json` matches the conversation at every request and on exit. The model may edit it while tools run.
- `ToolResultsMatchPendingCalls` — every completed `tool_result` matches its pending `tool_use` ID in order and has non-empty content (via the `"(no output)"` fallback).
- `MaxTokensNeverRunsTools` — a `max_tokens` response strips cut-off `tool_use` blocks and never enters tool execution.
- `PythonMemoryConsistency` — a stopped worker never holds live interpreter state (`pyProc = "stopped" => pyMem = "empty"`).
- `PythonCleanOnExit` — when Cody exits, `Python::drop` has killed the worker (`pyProc = "stopped" /\ pyMem = "empty"`).
- `TurnAndRetryBounds` — `turn <= MaxTurns`, `apiSuccessCount <= turn`, and `apiAttempt < MaxApiAttempts`.
- `AtifConsistency` — `trajectory.json` starts with `["system", "user"]`, has `2 + turn` steps and is saved at every loop boundary and on exit, and has `2 + turn - 1` steps mid-turn.
- `SummaryAndExitConsistency` — `summary.json`, `final_metrics.exit_reason`, and process exit codes (`0` for `done`, `1` for `api_error`/`refusal`, `3` for `max_turns`) are written together only on exit.

### Action & liveness properties (`Cody.tla`, under `WF_vars(Next)`)

- `MonotonicProgress` — `turn`, `apiSuccessCount`, and `Len(atifSteps)` never decrease, and terminal states stutter forever.
- `PythonStatePersistence` — live Python interpreter state is never lost across turns, API retries, `max_tokens`, context compaction, invalid tool calls, or caught Python exceptions; it is lost only when the worker is killed (timeout/death) or Cody exits.
- `EventuallyTerminates` — `<>(pc = "Done")` when `--max-turns` is bounded.
- `ApiEventuallyResolves` — `[]((pc = "ApiCall") => <>(pc /= "ApiCall"))`.
- `ToolsEventuallyFinish` — `[]((pc = "ExecTools") => <>(pc = "FinalizeTurn"))`.

### Exhaustive history-validation properties (`HistoryValidationCheck.tla`)

- `ValidateEquivalence` — proves `ValidateHistory(msgs)` is equivalent to `AllRolesValid(msgs) /\ AllHaveContent(msgs) /\ StartsAndEndsWithUser(msgs) /\ EveryToolUseMatched(msgs)` across all 16,105 representative message sequences up to length 4.
- `AppendPreservesValidity` — proves that appending either a tool turn or a `max_tokens` turn preserves `ValidateHistory`.

## Edge cases highlighted by the model

- **`validate_history` vs strict Anthropic history**: `validate_history` guarantees non-empty arrays starting and ending with `"user"` and no unmatched `tool_use`, but does not reject consecutive same-role messages (when no `tool_use` is pending) or orphan `tool_result` blocks (`StrictHistory` in `HistoryValidation.tla` captures the stricter predicate for comparison).
- **`max_tokens` precedence**: `stop_reason == "max_tokens"` is handled before `calls.is_empty()`, so a truncated reply with no tool calls continues the loop with a cut-off notice rather than ending the task.
- **Malformed worker JSON**: in `src/python.rs`, receiving unparseable JSON from the Python worker returns an error outcome without killing the worker process (unlike timeout, pipe disconnect, or stdin write failure).

## Run TLC

Install Java and download `tla2tools.jar` from <https://github.com/tlaplus/tlaplus/releases>, then run:

```sh
TLA2TOOLS_JAR=/path/to/tla2tools.jar spec/check.sh
```
