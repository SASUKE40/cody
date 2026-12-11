--------------------------- MODULE HistoryValidation ---------------------------
(*
 * Formal specification of Cody's message history validation (`validate_history`
 * in src/main.rs) and the structural invariants it enforces when the model
 * rewrites `context.json` to compact its conversation history.
 *
 * A message is modeled as a record:
 *   [role |-> r, hasContent |-> b, toolUses |-> U, toolResults |-> R]
 * where:
 *   - r \in {"user", "assistant", "other"}
 *   - b \in BOOLEAN  (whether the JSON object has a "content" field)
 *   - U \subseteq ToolIds  (IDs of `tool_use` content blocks)
 *   - R \subseteq ToolIds  (IDs of `tool_result` content blocks)
 *)

EXTENDS Naturals, Sequences, FiniteSets

\* Convenience constructors for well-formed messages produced by Cody.
UserMsg(resultIds) ==
    [role |-> "user", hasContent |-> TRUE, toolUses |-> {}, toolResults |-> resultIds]

AssistantMsg(useIds) ==
    [role |-> "assistant", hasContent |-> TRUE, toolUses |-> useIds, toolResults |-> {}]

(*
 * Exact formalization of `validate_history` (src/main.rs).
 *
 * Walks `msgs` left-to-right maintaining the set `pending` of unmatched
 * `tool_use` IDs from the preceding assistant message:
 *   - On a "user" message: removes matching `tool_result` IDs from `pending`
 *     and requires `pending` to become empty.
 *   - On an "assistant" message: requires `pending` to already be empty, then
 *     replaces `pending` with this message's `tool_use` IDs.
 * Finally requires the array to be non-empty and to start and end with "user".
 *)
RECURSIVE ValidateStep(_, _, _)
ValidateStep(msgs, idx, pending) ==
    IF idx > Len(msgs) THEN
        pending = {}
    ELSE
        LET m == msgs[idx] IN
        IF m.role \notin {"user", "assistant"} \/ ~m.hasContent THEN
            FALSE
        ELSE IF m.role = "user" THEN
            LET remaining == pending \ m.toolResults IN
            IF remaining /= {} THEN
                FALSE
            ELSE
                ValidateStep(msgs, idx + 1, {})
        ELSE \* m.role = "assistant"
            IF pending /= {} THEN
                FALSE
            ELSE
                ValidateStep(msgs, idx + 1, m.toolUses)

ValidateHistory(msgs) ==
    /\ Len(msgs) > 0
    /\ msgs[1].role = "user"
    /\ msgs[Len(msgs)].role = "user"
    /\ ValidateStep(msgs, 1, {})

(*
 * Independent structural properties guaranteed by `ValidateHistory`.
 *)
AllRolesValid(msgs) ==
    \A i \in 1..Len(msgs) : msgs[i].role \in {"user", "assistant"}

AllHaveContent(msgs) ==
    \A i \in 1..Len(msgs) : msgs[i].hasContent

StartsAndEndsWithUser(msgs) ==
    /\ Len(msgs) > 0
    /\ msgs[1].role = "user"
    /\ msgs[Len(msgs)].role = "user"

(*
 * Every assistant message that contains `tool_use` blocks is immediately
 * followed by a "user" message whose `tool_result` blocks cover all of them.
 *)
EveryToolUseMatched(msgs) ==
    \A i \in 1..Len(msgs) :
        (msgs[i].role = "assistant" /\ msgs[i].toolUses /= {}) =>
            /\ i < Len(msgs)
            /\ msgs[i + 1].role = "user"
            /\ msgs[i].toolUses \subseteq msgs[i + 1].toolResults

(*
 * Turn-append operations performed by Cody's main loop (src/main.rs).
 *)
AppendToolTurn(msgs, toolIds) ==
    msgs \o <<AssistantMsg(toolIds), UserMsg(toolIds)>>

AppendMaxTokensTurn(msgs) ==
    msgs \o <<AssistantMsg({}), UserMsg({})>>

(*
 * Stricter properties NOT enforced by `validate_history` (documented for
 * comparison): alternating roles, no orphan `tool_result` IDs, and no
 * cross-role tool blocks.
 *)
AlternatingRoles(msgs) ==
    \A i \in 1..(Len(msgs) - 1) : msgs[i].role /= msgs[i + 1].role

NoOrphanToolResults(msgs) ==
    /\ (Len(msgs) > 0 => msgs[1].toolResults = {})
    /\ \A i \in 2..Len(msgs) :
        msgs[i].role = "user" =>
            /\ (msgs[i - 1].role = "assistant" =>
                    msgs[i].toolResults \subseteq msgs[i - 1].toolUses)
            /\ (msgs[i - 1].role /= "assistant" =>
                    msgs[i].toolResults = {})

StrictHistory(msgs) ==
    /\ ValidateHistory(msgs)
    /\ AlternatingRoles(msgs)
    /\ NoOrphanToolResults(msgs)
    /\ \A i \in 1..Len(msgs) :
        /\ (msgs[i].role = "user" => msgs[i].toolUses = {})
        /\ (msgs[i].role = "assistant" => msgs[i].toolResults = {})

================================================================================
