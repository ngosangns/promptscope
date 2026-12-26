------------------------------- MODULE Window -------------------------------
\* apps/promptscope-gpui: the background jobs of the window. A scan, an update
\* check or install, and the report loads of the Replay panel run at once and
\* finish in any order. Each rule below has a switch that restores the fault.
EXTENDS Naturals, FiniteSets

CONSTANTS
    Sessions,     \* session ids
    Limit,        \* reports the Replay cache holds
    MaxScans,     \* bound on rescans
    OwnFlag,      \* a finished job ends only itself (Jobs)
    KeepShown,    \* eviction spares the new and the selected report (keep_report)
    Generation    \* a load started before a rescan is dropped

ASSUME Limit >= 2

VARIABLES
    gen,          \* bumped by every scan
    scanJobs,     \* generations of the scans still running
    updateJob,    \* an update check or install is running
    scanShown,    \* the scan spinner
    updateShown,  \* the update button's spinner
    selected,     \* the session the Replay panel shows, or None
    loading,      \* the session it is waiting for, or None
    loads,        \* report loads in flight: <<session, generation>>
    cache         \* cached reports: <<session, generation that made it>>

None == "none"
vars == <<gen, scanJobs, updateJob, scanShown, updateShown, selected, loading, loads, cache>>

Cached == {entry[1] : entry \in cache}

Init ==
    /\ gen = 0 /\ scanJobs = {} /\ updateJob = FALSE
    /\ scanShown = FALSE /\ updateShown = FALSE
    /\ selected = None /\ loading = None /\ loads = {} /\ cache = {}

StartScan ==
    /\ gen < MaxScans
    /\ gen' = gen + 1
    /\ scanJobs' = scanJobs \cup {gen + 1}
    /\ scanShown' = TRUE
    /\ selected' = None /\ loading' = None /\ cache' = {}
    /\ UNCHANGED <<updateJob, updateShown, loads>>

FinishScan(g) ==
    /\ g \in scanJobs
    /\ scanJobs' = scanJobs \ {g}
    /\ IF g = gen
          THEN /\ scanShown' = FALSE
               /\ updateShown' = IF OwnFlag THEN updateShown ELSE FALSE
          ELSE UNCHANGED <<scanShown, updateShown>>
    /\ UNCHANGED <<gen, updateJob, selected, loading, loads, cache>>

StartUpdate ==
    /\ ~updateShown          \* a spinning button cannot be pressed
    /\ ~updateJob            \* one job modelled; the updater locks against two
    /\ updateJob' = TRUE /\ updateShown' = TRUE
    /\ UNCHANGED <<gen, scanJobs, scanShown, selected, loading, loads, cache>>

FinishUpdate ==
    /\ updateJob
    /\ updateJob' = FALSE /\ updateShown' = FALSE
    /\ scanShown' = IF OwnFlag THEN scanShown ELSE FALSE
    /\ UNCHANGED <<gen, scanJobs, selected, loading, loads, cache>>

Select(s) ==
    /\ selected' = s
    /\ IF s \in Cached
          THEN loading' = None /\ UNCHANGED loads
          ELSE loading' = s /\ loads' = loads \cup {<<s, gen>>}
    /\ UNCHANGED <<gen, scanJobs, updateJob, scanShown, updateShown, cache>>

\* Any entry but the protected ones may go: a hash map has no order.
Evicted(full, new) ==
    IF Cardinality(full) <= Limit THEN {full}
    ELSE {full \ {old} : old \in
            {e \in full : ~KeepShown \/ (e[1] # new /\ e[1] # selected)}}

FinishLoad(load) ==
    LET s == load[1]
        current == ~Generation \/ load[2] = gen
    IN
    /\ load \in loads
    /\ loads' = loads \ {load}
    /\ IF current
          THEN /\ cache' \in Evicted({e \in cache : e[1] # s} \cup {load}, s)
               /\ loading' = IF selected = s THEN None ELSE loading
          ELSE UNCHANGED <<cache, loading>>
    /\ UNCHANGED <<gen, scanJobs, updateJob, scanShown, updateShown, selected>>

Next ==
    \/ StartScan \/ StartUpdate \/ FinishUpdate
    \/ \E g \in scanJobs : FinishScan(g)
    \/ \E s \in Sessions : Select(s)
    \/ \E load \in loads : FinishLoad(load)

Spec == Init /\ [][Next]_vars

(* Rules *)
UpdateSpinnerTrue == updateShown = updateJob
ScanSpinnerTrue == scanShown = (gen \in scanJobs)
ShownPresent == selected # None /\ loading # selected => selected \in Cached
NoStaleReport == \A entry \in cache : entry[2] = gen
=============================================================================
