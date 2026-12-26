------------------------------- MODULE Update -------------------------------
\* Two `promptscope update` runs installing over one another, each of which can
\* die between any two filesystem operations (go/internal/updater).
EXTENDS Naturals

CONSTANTS
    Versions,           \* release numbers
    Start,              \* the installed one
    AtomicReplace,      \* the old file is linked aside, then renamed over
    CheckInstalledUnderLock

Runs == {"a", "b"}
None == 0

VARIABLES
    files,      \* versions present at their install path
    link,       \* version ~/.local/bin/promptscope points at
    latest,     \* newest published release
    pc, want, force, lock

vars == <<files, link, latest, pc, want, force, lock>>

Init ==
    /\ files = {Start} /\ link = Start /\ latest = Start
    /\ pc = [r \in Runs |-> "idle"]
    /\ want = [r \in Runs |-> None]
    /\ force \in [Runs -> BOOLEAN]
    /\ lock = "none"

Publish ==
    /\ \E v \in Versions : v > latest /\ latest' = v
    /\ UNCHANGED <<files, link, pc, want, force, lock>>

\* Fetch the latest release and compare it with the running version, which is
\* the one installed when the process started. No lock yet.
Fetch(r) ==
    /\ pc[r] = "idle"
    /\ IF latest > link \/ (latest = link /\ force[r])
         THEN want' = [want EXCEPT ![r] = latest] /\ pc' = [pc EXCEPT ![r] = "staged"]
         ELSE want' = want /\ pc' = [pc EXCEPT ![r] = "done"]
    /\ UNCHANGED <<files, link, latest, force, lock>>

Lock(r) ==
    /\ pc[r] = "staged" /\ lock = "none"
    /\ IF CheckInstalledUnderLock /\ want[r] < link
         THEN pc' = [pc EXCEPT ![r] = "done"] /\ lock' = lock
         ELSE pc' = [pc EXCEPT ![r] = "locked"] /\ lock' = r
    /\ UNCHANGED <<files, link, latest, want, force>>

\* Without the atomic form an existing file is renamed away first.
MoveAside(r) ==
    /\ pc[r] = "locked"
    /\ files' = IF AtomicReplace THEN files ELSE files \ {want[r]}
    /\ pc' = [pc EXCEPT ![r] = "aside"]
    /\ UNCHANGED <<link, latest, want, force, lock>>

PutInPlace(r) ==
    /\ pc[r] = "aside"
    /\ files' = files \cup {want[r]}
    /\ pc' = [pc EXCEPT ![r] = "placed"]
    /\ UNCHANGED <<link, latest, want, force, lock>>

PublishLink(r) ==
    /\ pc[r] = "placed"
    /\ link' = want[r]
    /\ pc' = [pc EXCEPT ![r] = "linked"]
    /\ UNCHANGED <<files, latest, want, force, lock>>

Prune(r) ==
    /\ pc[r] = "linked"
    /\ files' = files \cap {want[r], link}
    /\ pc' = [pc EXCEPT ![r] = "done"]
    /\ lock' = "none"
    /\ UNCHANGED <<link, latest, want, force>>

Crash(r) ==
    /\ pc[r] \notin {"idle", "done"}
    /\ pc' = [pc EXCEPT ![r] = "done"]
    /\ lock' = IF lock = r THEN "none" ELSE lock
    /\ UNCHANGED <<files, link, latest, want, force>>

Next ==
    \/ Publish
    \/ \E r \in Runs :
        Fetch(r) \/ Lock(r) \/ MoveAside(r) \/ PutInPlace(r)
        \/ PublishLink(r) \/ Prune(r) \/ Crash(r)

Spec == Init /\ [][Next]_vars

\* The installed command always runs, whatever died and when.
LinkRuns == link \in files
\* The command never goes back to an older release.
NoDowngrade == [][link' >= link]_vars
=============================================================================
