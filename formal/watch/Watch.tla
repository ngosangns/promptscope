------------------------------- MODULE Watch -------------------------------
\* One session followed by `promptscope watch`
\* (rust/promptscope-core/src/watch.rs). Another process appends to the log at
\* any time; the filesystem event for a write may never arrive.
EXTENDS Naturals

CONSTANTS
    MaxWrites,      \* writes the agent makes
    Debounce,       \* ticks a dirty session waits before it is analyzed
    StampFirst,     \* the sweep baseline is taken before the log is read
    RescanKeepsBaseline,
    RescanKeepsRow,
    DebounceFromFirstEvent

None == 99          \* no row, no baseline, not dirty, not reading

VARIABLES
    ver,        \* what is on disk; the mtime changes with it
    fp,         \* the part of the content the scan fingerprint can see
    idxFp,      \* fingerprint held in the index
    row,        \* content version the live row was built from
    base,       \* mtime the sweep compares with
    age,        \* ticks on the debounce clock
    waited,     \* ticks since the oldest change that is still not read
    reading,    \* version the analysis in flight read
    shown       \* a row has been published

vars == <<ver, fp, idxFp, row, base, age, waited, reading, shown>>

Init ==
    /\ ver = 0 /\ fp = 0 /\ idxFp = 0
    /\ row = None /\ base = None /\ age = None /\ waited = 0
    /\ reading = 0              \* startup analyzes right away
    /\ shown = FALSE

Mark(a) == IF DebounceFromFirstEvent /\ a # None THEN a ELSE 0

\* `seenByFp`: a Grok write to updates.jsonl changes no fingerprint field.
\* `event`: the FS event is delivered, or it is lost.
Write(seenByFp, event) ==
    /\ ver < MaxWrites
    /\ ver' = ver + 1
    /\ fp' = IF seenByFp THEN ver + 1 ELSE fp
    /\ age' = IF event THEN Mark(age) ELSE age
    /\ UNCHANGED <<idxFp, row, base, waited, reading, shown>>

\* Time passes. A due session is analyzed before the clock moves on.
Tick ==
    /\ age # None /\ age < Debounce /\ reading = None
    /\ age' = age + 1
    /\ waited' = IF waited <= Debounce THEN waited + 1 ELSE waited
    /\ UNCHANGED <<ver, fp, idxFp, row, base, reading, shown>>

Begin ==
    /\ reading = None /\ age # None /\ age >= Debounce
    /\ reading' = ver
    /\ base' = IF StampFirst THEN ver ELSE base
    /\ age' = None /\ waited' = 0
    /\ UNCHANGED <<ver, fp, idxFp, row, shown>>

End ==
    /\ reading # None
    /\ row' = reading
    /\ reading' = None
    /\ shown' = TRUE
    \* The old startup stamped every analyzed session after reading it.
    /\ base' = IF ~StampFirst /\ ~shown THEN ver ELSE base
    /\ UNCHANGED <<ver, fp, idxFp, age, waited>>

Sweep ==
    /\ reading = None /\ row # None
    /\ base # ver
    /\ base' = ver
    /\ age' = IF age = None THEN 0 ELSE age
    /\ UNCHANGED <<ver, fp, idxFp, row, waited, reading, shown>>

Rescan ==
    /\ reading = None
    /\ idxFp' = fp
    /\ IF fp # idxFp
         THEN /\ row' = IF RescanKeepsRow THEN row ELSE None
              /\ age' = Mark(age)
         ELSE UNCHANGED <<row, age>>
    /\ base' = IF ~RescanKeepsBaseline /\ row' # None THEN ver ELSE base
    /\ UNCHANGED <<ver, fp, waited, reading, shown>>

Next ==
    \/ \E s, e \in BOOLEAN : Write(s, e)
    \/ Tick \/ Begin \/ End \/ Sweep \/ Rescan

Spec ==
    /\ Init /\ [][Next]_vars
    /\ WF_vars(Tick) /\ WF_vars(Begin) /\ WF_vars(End)
    /\ WF_vars(Sweep) /\ WF_vars(Rescan)

\* A published row does not disappear while the session exists.
NoVanish == shown => row # None
\* A change waits at most the debounce, however often the agent writes.
Prompt == waited <= Debounce
\* Once writes stop, the row shows what is on disk.
Converges == <>[](row = ver)
=============================================================================
