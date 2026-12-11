------------------------ MODULE HistoryValidationCheck -------------------------
(*
 * Exhaustive TLC check of `HistoryValidation` over all representative message
 * sequences up to length `MaxLen`.
 *
 * Proves:
 *   1. Soundness & completeness of `ValidateHistory` against the declarative
 *      structural predicates (`AllRolesValid`, `AllHaveContent`,
 *      `StartsAndEndsWithUser`, `EveryToolUseMatched`).
 *   2. Preservation of `ValidateHistory` under `AppendToolTurn` and
 *      `AppendMaxTokensTurn`.
 *)

EXTENDS Naturals, Sequences, FiniteSets, HistoryValidation

CONSTANTS
    ToolIds,
    MaxLen

VARIABLE msgs

MsgAlphabet ==
    {[role |-> "user", hasContent |-> TRUE, toolUses |-> {}, toolResults |-> r]
        : r \in SUBSET ToolIds}
    \cup
    {[role |-> "assistant", hasContent |-> TRUE, toolUses |-> u, toolResults |-> {}]
        : u \in SUBSET ToolIds}
    \cup
    {[role |-> "user", hasContent |-> FALSE, toolUses |-> {}, toolResults |-> {}],
     [role |-> "assistant", hasContent |-> FALSE, toolUses |-> {}, toolResults |-> {}],
     [role |-> "other", hasContent |-> TRUE, toolUses |-> {}, toolResults |-> {}]}

Init ==
    msgs = <<>>

Next ==
    \/ (Len(msgs) < MaxLen /\ \E m \in MsgAlphabet : msgs' = Append(msgs, m))
    \/ (Len(msgs) = MaxLen /\ UNCHANGED msgs)

Spec == Init /\ [][Next]_msgs

(*
 * Theorem 1 (Equivalence): `ValidateHistory(msgs)` holds if and only if
 * `msgs` satisfies all four declarative structural invariants.
 *)
ValidateEquivalence ==
    ValidateHistory(msgs) <=>
        /\ AllRolesValid(msgs)
        /\ AllHaveContent(msgs)
        /\ StartsAndEndsWithUser(msgs)
        /\ EveryToolUseMatched(msgs)

(*
 * Theorem 2 (Turn-Append Preservation): Whenever `msgs` is valid, appending
 * a tool turn (for any non-empty subset of `ToolIds`) or a `max_tokens`
 * cut-off turn preserves `ValidateHistory`.
 *)
AppendPreservesValidity ==
    ValidateHistory(msgs) =>
        /\ ValidateHistory(AppendMaxTokensTurn(msgs))
        /\ \A ids \in (SUBSET ToolIds) \ {{}} :
            ValidateHistory(AppendToolTurn(msgs, ids))

================================================================================
