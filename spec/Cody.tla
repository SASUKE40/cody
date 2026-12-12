-------------------------------- MODULE Cody -----------------------------------
(*
 * Formal TLA+ specification of Cody, a minimal coding-agent harness in Rust
 * with one loop and one tool (`code`, a persistent Python interpreter).
 *
 * Source traceability:
 *   - Main turn loop, stop-reason dispatch, tool execution, context compaction,
 *     and summary output: `src/main.rs`
 *   - Messages API client with retry loop: `src/api.rs`
 *   - Persistent Python worker lifecycle & process-group kill: `src/python.rs`
 *   - Python worker execution & exception/SystemExit handling: `src/runner.py`
 *   - ATIF trajectory persistence & running metrics: `src/atif.rs`
 *)

EXTENDS Integers, Sequences, FiniteSets, HistoryValidation

CONSTANTS
    MaxTurns,          \* Bound for `--max-turns` (Nat; 0 is valid)
    MaxApiAttempts,    \* Max POST /v1/messages attempts per turn (8 in src/api.rs)
    MaxCallsPerTurn    \* Max `tool_use` calls in one assistant turn (>= 1)

ASSUME
    /\ MaxTurns \in Nat
    /\ MaxApiAttempts \in Nat \ {0}
    /\ MaxCallsPerTurn \in Nat \ {0}

VARIABLES
    \* Harness control state & exit status (src/main.rs)
    pc,
    turn,
    apiAttempt,
    exitReason,
    exitCode,

    \* Conversation history & model-driven context compaction (src/main.rs)
    messages,
    contextFile,
    contextSnapshot,
    pendingCalls,
    callIdx,
    turnResults,
    lastStopReason,

    \* Persistent Python worker process & in-memory namespace (src/python.rs, src/runner.py)
    pyProc,
    pyMem,

    \* Token/response accounting & persisted artifacts (src/main.rs, src/atif.rs)
    apiSuccessCount,
    atifSteps,
    atifSaved,
    atifHasFinal,
    summaryWritten

vars == <<
    pc, turn, apiAttempt, exitReason, exitCode,
    messages, contextFile, contextSnapshot, pendingCalls, callIdx, turnResults, lastStopReason,
    pyProc, pyMem,
    apiSuccessCount, atifSteps, atifSaved, atifHasFinal, summaryWritten
>>

--------------------------------------------------------------------------------
(* Domain definitions & representative candidate histories *)

PCStates == {"LoopCheck", "ApiCall", "HandleResponse", "ExecTools", "FinalizeTurn", "Done"}
ExitReasons == {"none", "done", "max_turns", "api_error", "refusal"}
ExitCodes == {-1, 0, 1, 3}
StopReasons == {"none", "end_turn", "tool_use", "max_tokens", "refusal"}
PyProcs == {"stopped", "alive"}
PyMems == {"empty", "dirty"}
AtifSources == {"system", "user", "agent"}

\* Tool call IDs are homogeneous <<turn, idx>> pairs; <<0, 1>> is reserved for
\* compacted histories written by the model to `context.json`.
CompactToolId == <<0, 1>>
AllToolIds == {<<t, k>> : t \in 0..MaxTurns, k \in 1..MaxCallsPerTurn}

\* Representative `context.json` payloads that user Python code may write:
\*   - valid compacted 1-message summary (as in tests/mock_api.rs)
\*   - valid 3-message history with matched tool_use / tool_result
\*   - invalid: empty array
\*   - invalid: ends with assistant (dangling tool_use)
\*   - invalid: unmatched tool_use followed by user message without tool_result
\*   - invalid: corrupt JSON / unreadable (deleted) file
ValidSummaryHistory ==
    <<UserMsg({})>>

ValidPairHistory ==
    <<UserMsg({}), AssistantMsg({CompactToolId}), UserMsg({CompactToolId})>>

InvalidEmptyHistory ==
    <<>>

InvalidTrailingAssistant ==
    <<UserMsg({}), AssistantMsg({CompactToolId})>>

InvalidUnmatchedToolUse ==
    <<UserMsg({}), AssistantMsg({CompactToolId}), UserMsg({})>>

\* Homogeneous representation of `context.json` on disk:
\*   - kind = "none": file not yet written
\*   - kind = "unreadable": file deleted or unreadable by Cody
\*   - kind = "corrupt": file contains invalid JSON
\*   - kind = "json": file contains parsed JSON array `msgs`
CtxNone == [kind |-> "none", msgs |-> <<>>]
CtxUnreadable == [kind |-> "unreadable", msgs |-> <<>>]
CtxCorrupt == [kind |-> "corrupt", msgs |-> <<>>]
CtxJson(ms) == [kind |-> "json", msgs |-> ms]

ContextWriteTargets(current) ==
    {
        current,
        CtxJson(ValidSummaryHistory),
        CtxJson(ValidPairHistory),
        CtxJson(InvalidEmptyHistory),
        CtxJson(InvalidTrailingAssistant),
        CtxJson(InvalidUnmatchedToolUse),
        CtxCorrupt,
        CtxUnreadable
    }

\* Possible non-empty `tool_use` call sequences for turn `t` (length 1..MaxCallsPerTurn).
CallSequencesForTurn(t) ==
    UNION {
        [1..n -> {[id |-> <<t, k>>, validCode |-> v] : k \in 1..n, v \in BOOLEAN}]
            : n \in 1..MaxCallsPerTurn
    }

\* Restrict so position `k` carries deterministic call ID `<<t, k>>`.
WellIndexedCallSeqs(t) ==
    {s \in CallSequencesForTurn(t) : \A k \in 1..Len(s) : s[k].id = <<t, k>>}

\* Candidate responses returned on HTTP 200 from `/v1/messages`.
ApiResponses(t) ==
    {[stop |-> "refusal", calls |-> <<>>]}
    \cup
    {[stop |-> "end_turn", calls |-> <<>>]}
    \cup
    {[stop |-> "max_tokens", calls |-> <<>>],
     [stop |-> "max_tokens", calls |-> <<[id |-> <<t, 1>>, validCode |-> TRUE]>>]}
    \cup
    {[stop |-> "tool_use", calls |-> s] : s \in WellIndexedCallSeqs(t)}

--------------------------------------------------------------------------------
(* Initial state: src/main.rs lines 289-312 *)

Init ==
    /\ pc = "LoopCheck"
    /\ turn = 0
    /\ apiAttempt = 0
    /\ exitReason = "none"
    /\ exitCode = -1
    /\ messages = <<UserMsg({})>>
    /\ contextFile = CtxJson(messages)
    /\ contextSnapshot = contextFile
    /\ pendingCalls = <<>>
    /\ callIdx = 1
    /\ turnResults = <<>>
    /\ lastStopReason = "none"
    /\ pyProc = "stopped"
    /\ pyMem = "empty"
    /\ apiSuccessCount = 0
    /\ atifSteps = <<"system", "user">>
    /\ atifSaved = TRUE
    /\ atifHasFinal = FALSE
    /\ summaryWritten = FALSE

--------------------------------------------------------------------------------
(* Helper: common cleanup in `finish(...)` + `impl Drop for Python` *)

Finish(reason, code, newAtifSteps) ==
    /\ pc' = "Done"
    /\ exitReason' = reason
    /\ exitCode' = code
    /\ atifSteps' = newAtifSteps
    /\ atifSaved' = TRUE
    /\ atifHasFinal' = TRUE
    /\ summaryWritten' = TRUE
    \* `Python::drop` kills the process group when `run` returns.
    /\ pyProc' = "stopped"
    /\ pyMem' = "empty"

--------------------------------------------------------------------------------
(* Actions *)

\* Top of main loop: `--max-turns` reached -> exit 3 (src/main.rs:337-340).
HitMaxTurns ==
    /\ pc = "LoopCheck"
    /\ turn >= MaxTurns
    /\ Finish("max_turns", 3, atifSteps)
    /\ UNCHANGED <<turn, apiAttempt, messages, contextFile, contextSnapshot,
                   pendingCalls, callIdx, turnResults, lastStopReason, apiSuccessCount>>

\* Top of main loop: begin next turn and enter `client.create` (src/main.rs:341).
StartTurn ==
    /\ pc = "LoopCheck"
    /\ turn < MaxTurns
    /\ pc' = "ApiCall"
    /\ turn' = turn + 1
    /\ apiAttempt' = 0
    /\ lastStopReason' = "none"
    /\ UNCHANGED <<exitReason, exitCode, messages, contextFile, contextSnapshot,
                   pendingCalls, callIdx, turnResults, pyProc, pyMem,
                   apiSuccessCount, atifSteps, atifSaved, atifHasFinal, summaryWritten>>

\* `client.create`: retryable HTTP 408/409/429/5xx or transport error (src/api.rs:64-95).
ApiRetry ==
    /\ pc = "ApiCall"
    /\ apiAttempt + 1 < MaxApiAttempts
    /\ apiAttempt' = apiAttempt + 1
    /\ UNCHANGED <<pc, turn, exitReason, exitCode, messages, contextFile, contextSnapshot,
                   pendingCalls, callIdx, turnResults, lastStopReason, pyProc, pyMem,
                   apiSuccessCount, atifSteps, atifSaved, atifHasFinal, summaryWritten>>

\* `client.create`: non-retryable 4xx, bad JSON on 200, or retries exhausted (src/api.rs:89-96, src/main.rs:356-362).
ApiFail ==
    /\ pc = "ApiCall"
    /\ Finish("api_error", 1, Append(atifSteps, "system"))
    /\ apiAttempt' = 0
    /\ UNCHANGED <<turn, messages, contextFile, contextSnapshot,
                   pendingCalls, callIdx, turnResults, lastStopReason, apiSuccessCount>>

\* `client.create`: HTTP 200 with valid JSON; updates `totals` (src/main.rs:354-365).
ApiSuccess ==
    /\ pc = "ApiCall"
    /\ \E resp \in ApiResponses(turn) :
        /\ pc' = "HandleResponse"
        /\ lastStopReason' = resp.stop
        /\ pendingCalls' = resp.calls
        /\ apiSuccessCount' = apiSuccessCount + 1
        /\ apiAttempt' = 0
    /\ UNCHANGED <<turn, exitReason, exitCode, messages, contextFile, contextSnapshot,
                   callIdx, turnResults, pyProc, pyMem,
                   atifSteps, atifSaved, atifHasFinal, summaryWritten>>

\* `stop_reason == "refusal"` -> record agent step and exit 1 (src/main.rs:395-401).
HandleRefusal ==
    /\ pc = "HandleResponse"
    /\ lastStopReason = "refusal"
    /\ Finish("refusal", 1, Append(atifSteps, "agent"))
    /\ pendingCalls' = <<>>
    /\ UNCHANGED <<turn, apiAttempt, messages, contextFile, contextSnapshot,
                   callIdx, turnResults, lastStopReason, apiSuccessCount>>

\* Publish a completed turn. UserMsg abstracts text, including the status line.
Publish(history) ==
    /\ messages' = history
    /\ contextFile' = CtxJson(history)
    /\ contextSnapshot' = contextFile'

\* `stop_reason == "max_tokens"` -> drop cut-off tool_use blocks, keep text, notify model,
\* save ATIF, and continue loop (src/main.rs:404-420). Checked before `calls.is_empty()`.
HandleMaxTokens ==
    /\ pc = "HandleResponse"
    /\ lastStopReason = "max_tokens"
    /\ pc' = "LoopCheck"
    /\ Publish(AppendMaxTokensTurn(messages))
    /\ pendingCalls' = <<>>
    /\ atifSteps' = Append(atifSteps, "agent")
    /\ atifSaved' = TRUE
    /\ UNCHANGED <<turn, apiAttempt, exitReason, exitCode, callIdx, turnResults,
                   lastStopReason, pyProc, pyMem, apiSuccessCount, atifHasFinal, summaryWritten>>

\* No `tool_use` blocks (and not refusal/max_tokens) -> task complete, exit 0 (src/main.rs:421-426).
HandleEndTurn ==
    /\ pc = "HandleResponse"
    /\ lastStopReason \notin {"refusal", "max_tokens"}
    /\ pendingCalls = <<>>
    /\ Finish("done", 0, Append(atifSteps, "agent"))
    /\ Publish(Append(messages, AssistantMsg({})))
    /\ UNCHANGED <<turn, apiAttempt, pendingCalls, callIdx, turnResults, lastStopReason, apiSuccessCount>>

\* The tool loop starts with the history already published for this request.
BeginToolCalls ==
    /\ pc = "HandleResponse"
    /\ lastStopReason \notin {"refusal", "max_tokens"}
    /\ Len(pendingCalls) > 0
    /\ pc' = "ExecTools"
    /\ callIdx' = 1
    /\ turnResults' = <<>>
    /\ UNCHANGED <<turn, apiAttempt, exitReason, exitCode, messages, contextFile, contextSnapshot, pendingCalls,
                   lastStopReason, pyProc, pyMem,
                   apiSuccessCount, atifSteps, atifSaved, atifHasFinal, summaryWritten>>

\* Tool call with unknown tool name or missing `code` string: error result, Python untouched (src/main.rs:440-442).
ExecInvalidCall ==
    /\ pc = "ExecTools"
    /\ callIdx <= Len(pendingCalls)
    /\ ~pendingCalls[callIdx].validCode
    /\ LET call == pendingCalls[callIdx]
           res == [toolUseId |-> call.id, isError |-> TRUE, nonEmpty |-> TRUE]
       IN
        /\ turnResults' = Append(turnResults, res)
        /\ callIdx' = callIdx + 1
    /\ UNCHANGED <<pc, turn, apiAttempt, exitReason, exitCode, messages,
                   contextFile, contextSnapshot, pendingCalls, lastStopReason,
                   pyProc, pyMem, apiSuccessCount, atifSteps, atifSaved, atifHasFinal, summaryWritten>>

\* Valid `code` call when Python is stopped and spawning fails (src/python.rs:70-74).
ExecCodeSpawnFail ==
    /\ pc = "ExecTools"
    /\ callIdx <= Len(pendingCalls)
    /\ pendingCalls[callIdx].validCode
    /\ pyProc = "stopped"
    /\ LET call == pendingCalls[callIdx]
           res == [toolUseId |-> call.id, isError |-> TRUE, nonEmpty |-> TRUE]
       IN
        /\ turnResults' = Append(turnResults, res)
        /\ callIdx' = callIdx + 1
    /\ UNCHANGED <<pc, turn, apiAttempt, exitReason, exitCode, messages,
                   contextFile, contextSnapshot, pendingCalls, lastStopReason,
                   pyProc, pyMem, apiSuccessCount, atifSteps, atifSaved, atifHasFinal, summaryWritten>>

\* Valid `code` call executed in the persistent Python worker (src/python.rs:75-103, src/runner.py).
\* Outcomes:
\*   - "ok": normal completion or caught SystemExit (worker alive, state persists)
\*   - "exception": caught BaseException (is_error=TRUE, worker alive, state persists)
\*   - "timeout": exceeded code_timeout (is_error=TRUE, process group killed, state lost)
\*   - "died": stdin write failure or stdout EOF / os._exit (is_error=TRUE, killed, state lost)
\*   - "bad_json": malformed worker stdout line (is_error=TRUE, worker NOT killed in python.rs:88)
ExecCodeRun ==
    /\ pc = "ExecTools"
    /\ callIdx <= Len(pendingCalls)
    /\ pendingCalls[callIdx].validCode
    /\ LET call == pendingCalls[callIdx] IN
       \E outcome \in {"ok", "exception", "timeout", "died", "bad_json"} :
       \E nextCtx \in ContextWriteTargets(contextFile) :
        /\ pyProc' = IF outcome \in {"timeout", "died"} THEN "stopped" ELSE "alive"
        /\ pyMem' = IF outcome \in {"timeout", "died"} THEN "empty"
                    ELSE IF outcome = "bad_json" THEN pyMem
                    ELSE "dirty"
        /\ contextFile' = nextCtx
        /\ turnResults' = Append(turnResults,
               [toolUseId |-> call.id,
                isError |-> (outcome /= "ok"),
                nonEmpty |-> TRUE])
        /\ callIdx' = callIdx + 1
    /\ UNCHANGED <<pc, turn, apiAttempt, exitReason, exitCode, messages,
                   contextSnapshot, pendingCalls, lastStopReason,
                   apiSuccessCount, atifSteps, atifSaved, atifHasFinal, summaryWritten>>

\* All tool calls for this turn finished (src/main.rs:446).
FinishToolLoop ==
    /\ pc = "ExecTools"
    /\ callIdx > Len(pendingCalls)
    /\ pc' = "FinalizeTurn"
    /\ UNCHANGED <<turn, apiAttempt, exitReason, exitCode, messages,
                   contextFile, contextSnapshot, pendingCalls, callIdx, turnResults,
                   lastStopReason, pyProc, pyMem,
                   apiSuccessCount, atifSteps, atifSaved, atifHasFinal, summaryWritten>>

\* Reconcile `context.json`, persist ATIF step, and append assistant+user turn (src/main.rs:449-490).
FinalizeTurn ==
    /\ pc = "FinalizeTurn"
    /\ LET baseMessages ==
               IF contextFile.kind /= "json" THEN
                   messages
               ELSE IF contextFile = contextSnapshot THEN
                   messages
               ELSE IF ValidateHistory(contextFile.msgs) THEN
                   contextFile.msgs
               ELSE
                   messages
           callIds == {pendingCalls[i].id : i \in 1..Len(pendingCalls)}
           resultIds == {turnResults[i].toolUseId : i \in 1..Len(turnResults)}
       IN
        /\ Publish(baseMessages \o <<AssistantMsg(callIds), UserMsg(resultIds)>>)
        /\ atifSteps' = Append(atifSteps, "agent")
        /\ atifSaved' = TRUE
        /\ pc' = "LoopCheck"
        /\ pendingCalls' = <<>>
        /\ turnResults' = <<>>
        /\ callIdx' = 1
    /\ UNCHANGED <<turn, apiAttempt, exitReason, exitCode,
                   lastStopReason, pyProc, pyMem,
                   apiSuccessCount, atifHasFinal, summaryWritten>>

\* Stuttering step once Cody has exited (prevents false deadlock at terminal states).
Terminated ==
    /\ pc = "Done"
    /\ UNCHANGED vars

Next ==
    \/ HitMaxTurns
    \/ StartTurn
    \/ ApiRetry
    \/ ApiFail
    \/ ApiSuccess
    \/ HandleRefusal
    \/ HandleMaxTokens
    \/ HandleEndTurn
    \/ BeginToolCalls
    \/ ExecInvalidCall
    \/ ExecCodeSpawnFail
    \/ ExecCodeRun
    \/ FinishToolLoop
    \/ FinalizeTurn
    \/ Terminated

Spec == Init /\ [][Next]_vars /\ WF_vars(Next)

--------------------------------------------------------------------------------
(* Safety Invariants *)

TypeOK ==
    /\ pc \in PCStates
    /\ turn \in 0..MaxTurns
    /\ apiAttempt \in 0..(MaxApiAttempts - 1)
    /\ exitReason \in ExitReasons
    /\ exitCode \in ExitCodes
    /\ contextFile.kind \in {"none", "unreadable", "corrupt", "json"}
    /\ contextSnapshot.kind \in {"none", "json"}
    /\ callIdx \in 1..(MaxCallsPerTurn + 1)
    /\ lastStopReason \in StopReasons
    /\ pyProc \in PyProcs
    /\ pyMem \in PyMems
    /\ apiSuccessCount \in 0..MaxTurns
    /\ \A i \in 1..Len(atifSteps) : atifSteps[i] \in AtifSources
    /\ atifSaved \in BOOLEAN
    /\ atifHasFinal \in BOOLEAN
    /\ summaryWritten \in BOOLEAN

\* Only an in-progress batch of tools can have unpublished edits.
ContextPublished ==
    /\ contextSnapshot = CtxJson(messages)
    /\ (pc \notin {"ExecTools", "FinalizeTurn"} => contextFile = contextSnapshot)

\* A final answer is saved without a trailing user message or another API call.
MessagesAlwaysValid ==
    /\ AllRolesValid(messages)
    /\ AllHaveContent(messages)
    /\ EveryToolUseMatched(messages)
    /\ IF exitReason = "done"
       THEN /\ messages[Len(messages)] = AssistantMsg({})
            /\ ValidateHistory(SubSeq(messages, 1, Len(messages) - 1))
       ELSE ValidateHistory(messages)

\* During tool execution and turn finalization, every completed tool_result matches
\* its corresponding pending tool_use ID and has non-empty content (via "(no output)").
ToolResultsMatchPendingCalls ==
    /\ (pc = "ExecTools" =>
            /\ Len(turnResults) = callIdx - 1
            /\ \A i \in 1..Len(turnResults) :
                /\ turnResults[i].toolUseId = pendingCalls[i].id
                /\ turnResults[i].nonEmpty)
    /\ (pc = "FinalizeTurn" =>
            /\ Len(turnResults) = Len(pendingCalls)
            /\ Len(pendingCalls) > 0
            /\ \A i \in 1..Len(turnResults) :
                /\ turnResults[i].toolUseId = pendingCalls[i].id
                /\ turnResults[i].nonEmpty)

\* `max_tokens` never enters tool execution.
MaxTokensNeverRunsTools ==
    (lastStopReason = "max_tokens") => (pc \notin {"ExecTools", "FinalizeTurn"})

\* Persistent Python memory cannot exist when the worker process is stopped.
PythonMemoryConsistency ==
    (pyProc = "stopped") => (pyMem = "empty")

\* `Python::drop` ensures no orphan Python worker survives process exit.
PythonCleanOnExit ==
    (pc = "Done") => (pyProc = "stopped" /\ pyMem = "empty")

\* Bounded turn count and API retry count.
TurnAndRetryBounds ==
    /\ turn <= MaxTurns
    /\ apiSuccessCount <= turn
    /\ apiAttempt < MaxApiAttempts

\* ATIF trajectory invariants:
\*   - Always starts with system prompt (step 1) and user task (step 2).
\*   - At every loop boundary and on exit, `Len(atifSteps) = 2 + turn` and saved.
\*   - Mid-turn (before the turn's step is committed), `Len(atifSteps) = 2 + turn - 1`.
AtifConsistency ==
    /\ Len(atifSteps) >= 2
    /\ atifSteps[1] = "system"
    /\ atifSteps[2] = "user"
    /\ (pc \in {"LoopCheck", "Done"} =>
            /\ Len(atifSteps) = 2 + turn
            /\ atifSaved = TRUE)
    /\ (pc \in {"ApiCall", "HandleResponse", "ExecTools", "FinalizeTurn"} =>
            Len(atifSteps) = 2 + turn - 1)

\* Exit reason, process exit code, ATIF final_metrics, and summary.json stay in lockstep.
SummaryAndExitConsistency ==
    /\ (pc /= "Done" =>
            /\ exitReason = "none"
            /\ exitCode = -1
            /\ ~atifHasFinal
            /\ ~summaryWritten)
    /\ (pc = "Done" =>
            /\ summaryWritten
            /\ atifHasFinal
            /\ atifSaved
            /\ (exitReason = "done" <=> exitCode = 0)
            /\ (exitReason \in {"api_error", "refusal"} <=> exitCode = 1)
            /\ (exitReason = "max_turns" <=> exitCode = 3))

--------------------------------------------------------------------------------
(* Action Properties (Temporal Safety) *)

\* Python state persistence: once live state exists (`pyProc = "alive" /\ pyMem = "dirty"`),
\* it is never lost across turns, API retries, `max_tokens`, context compaction, invalid tool
\* calls, or caught Python exceptions; it is lost only when the worker is killed (timeout/death)
\* or when Cody exits (`Python::drop`).
PythonStatePersistence ==
    [][
        (pyProc = "alive" /\ pyMem = "dirty" /\ pyMem' = "empty") =>
            (pyProc' = "stopped" /\ (pc' = "Done" \/ pc = "ExecTools"))
    ]_vars

\* Turn counter, successful API calls, and ATIF steps are monotonically non-decreasing;
\* once terminated, state is completely frozen.
MonotonicProgress ==
    [][
        /\ turn' >= turn
        /\ apiSuccessCount' >= apiSuccessCount
        /\ Len(atifSteps') >= Len(atifSteps)
        /\ (pc = "Done" => UNCHANGED vars)
    ]_vars

--------------------------------------------------------------------------------
(* Liveness Properties (under WF_vars(Next)) *)

\* With a finite `--max-turns` limit and bounded API retries, Cody always terminates.
EventuallyTerminates ==
    <>(pc = "Done")

\* Every API call loop resolves (succeeds or fails) within MaxApiAttempts.
ApiEventuallyResolves ==
    []((pc = "ApiCall") => <>(pc /= "ApiCall"))

\* Every tool execution phase eventually completes and enters FinalizeTurn.
ToolsEventuallyFinish ==
    []((pc = "ExecTools") => <>(pc = "FinalizeTurn"))

================================================================================
