--------------------------- MODULE MolyFSv2Crash ---------------------------
(***************************************************************************)
(* Bounded TLA+ crash-consistency model of `MolyFS v2`, Moly OS's          *)
(* copy-on-write, multi-slot, CRC32-verified SPI Flash file system.        *)
(*                                                                         *)
(* Exact Rust source anchors (verified against current tree):              *)
(*   - crates/moly-core/src/fs.rs:108-145  (occupied_mask & find_free_run) *)
(*   - crates/moly-core/src/fs.rs:264-270  (invalidate_extent)             *)
(*   - crates/moly-core/src/fs.rs:275-321  (write_extent: erase -> cont    *)
(*                                          payload -> sec0 payload ->     *)
(*                                          128 B CRC32 header LAST)       *)
(*   - crates/moly-core/src/fs.rs:353-455  (init(): 3-pass seq-desc mount) *)
(*   - crates/moly-core/src/fs.rs:492      (FS_TX TaskMutex serializes     *)
(*                                          concurrent multi-task writers) *)
(*   - crates/moly-core/src/fs.rs:525-610  (write()/write_tx(): disjoint   *)
(*                                          COW + post-commit invalidate)  *)
(*                                                                         *)
(* Model scope & explicit boundaries:                                      *)
(*   - 6 physical Flash slots (`0..5`), 2 files (`{1, 2}`), multi-slot     *)
(*     contiguous extents (`span \in {1, 2}`), bounded `MaxSeq = 3`.       *)
(*   - Models arbitrary mid-write `PowerLoss` at EVERY physical Flash      *)
(*     operation (per-slot erase, continuation payload write with optional *)
(*     adversarial ghost header bytes, sector-0 payload write, header      *)
(*     commit, and per-slot old-extent invalidation), including repeated   *)
(*     crash-recover-write-crash cycles.                                   *)
(*   - Scope note: models the normal disjoint copy-on-write path           *)
(*     (`fs.rs:532-540`). The disk-completely-full in-place fallback       *)
(*     (`fs.rs:542-554`, when `find_free_run` returns `None`) is           *)
(*     explicitly non-COW and outside the crash-atomicity guarantee.       *)
(*                                                                         *)
(* Verification modes:                                                     *)
(*   - "SAFE"                  : Exact MolyFS v2 COW + commit-header-last  *)
(*                               + CRC32 + 3-pass seq-desc mount           *)
(*   - "BUGGY_ERASE_OLD_FIRST" : Erases old extent BEFORE writing new one  *)
(*                               -> PowerLoss wipes committed file!        *)
(*   - "BUGGY_HEADER_FIRST"    : Writes header BEFORE payload (without     *)
(*                               CRC32 guard) -> PowerLoss mounts corrupt  *)
(*                               partial/erased payload!                   *)
(***************************************************************************)

EXTENDS Naturals, FiniteSets

CONSTANTS
    MaxSeq,   \* e.g. 3
    MODE      \* "SAFE" | "BUGGY_ERASE_OLD_FIRST" | "BUGGY_HEADER_FIRST"

Slots == 0..5
Files == {1, 2}

ASSUME
    /\ MaxSeq \in 2..5
    /\ MODE \in {"SAFE", "BUGGY_ERASE_OLD_FIRST", "BUGGY_HEADER_FIRST"}

VARIABLES
    \* Physical NOR Flash state per 16 KiB slot
    hdr_valid,     \* [Slots -> BOOLEAN] valid MFS2 header present at offset 0
    hdr_file,      \* [Slots -> {0} \cup Files]
    hdr_seq,       \* [Slots -> 0..MaxSeq]
    hdr_span,      \* [Slots -> 0..2]
    hdr_val,       \* [Slots -> 0..MaxSeq] payload revision / CRC tag
    hdr_is_ghost,  \* [Slots -> BOOLEAN] adversarial payload bytes in cont slot
    sec0_data,     \* [Slots -> 0..MaxSeq] sector 0 payload [128..] (0 = erased)
    cont_data,     \* [Slots -> 0..MaxSeq] continuation slot payload (0 = erased)

    \* Volatile RAM mount table (`FS.entries` + `next_seq`)
    m_present,     \* [Files -> BOOLEAN]
    m_slot,        \* [Files -> Slots]
    m_span,        \* [Files -> 0..2]
    m_seq,         \* [Files -> 0..MaxSeq]
    m_val,         \* [Files -> 0..MaxSeq]
    next_seq,      \* 1..(MaxSeq + 1)

    \* In-flight `write()` operation state
    op_phase,      \* "Idle"|"EraseOldBug"|"EraseTarget"|"WriteCont"|"WriteSec0"|"CommitHdr"|"InvalidateOld"
    op_file,       \* {0} \cup Files
    op_target,     \* Slots
    op_span,       \* 1..2
    op_seq,        \* 0..MaxSeq
    op_val,        \* 0..MaxSeq
    op_has_old,    \* BOOLEAN
    op_old_slot,   \* Slots
    op_old_span,   \* 1..2
    op_step,       \* 0..2 (per-slot erase cursor)
    op_committed,  \* BOOLEAN (TRUE once header landed on Flash)

    \* Ground-truth spec oracle (committed revision before current op) & power
    o_present,     \* [Files -> BOOLEAN]
    o_seq,         \* [Files -> 0..MaxSeq]
    o_val,         \* [Files -> 0..MaxSeq]
    power          \* "Up" | "Crashed" | "Recovered"

flashVars == <<hdr_valid, hdr_file, hdr_seq, hdr_span, hdr_val, hdr_is_ghost, sec0_data, cont_data>>
mountVars == <<m_present, m_slot, m_span, m_seq, m_val, next_seq>>
opVars    == <<op_phase, op_file, op_target, op_span, op_seq, op_val,
               op_has_old, op_old_slot, op_old_span, op_step, op_committed>>
specVars  == <<o_present, o_seq, o_val, power>>
vars      == <<hdr_valid, hdr_file, hdr_seq, hdr_span, hdr_val, hdr_is_ghost, sec0_data, cont_data,
               m_present, m_slot, m_span, m_seq, m_val, next_seq,
               op_phase, op_file, op_target, op_span, op_seq, op_val,
               op_has_old, op_old_slot, op_old_span, op_step, op_committed,
               o_present, o_seq, o_val, power>>

Phases == {"Idle", "EraseOldBug", "EraseTarget", "WriteCont", "WriteSec0", "CommitHdr", "InvalidateOld"}

TypeOK ==
    /\ hdr_valid    \in [Slots -> BOOLEAN]
    /\ hdr_file     \in [Slots -> ({0} \cup Files)]
    /\ hdr_seq      \in [Slots -> 0..MaxSeq]
    /\ hdr_span     \in [Slots -> 0..2]
    /\ hdr_val      \in [Slots -> 0..MaxSeq]
    /\ hdr_is_ghost \in [Slots -> BOOLEAN]
    /\ sec0_data    \in [Slots -> 0..MaxSeq]
    /\ cont_data    \in [Slots -> 0..MaxSeq]
    /\ m_present    \in [Files -> BOOLEAN]
    /\ m_slot       \in [Files -> Slots]
    /\ m_span       \in [Files -> 0..2]
    /\ m_seq        \in [Files -> 0..MaxSeq]
    /\ m_val        \in [Files -> 0..MaxSeq]
    /\ next_seq     \in 1..(MaxSeq + 1)
    /\ op_phase     \in Phases
    /\ op_file      \in ({0} \cup Files)
    /\ op_target    \in Slots
    /\ op_span      \in 1..2
    /\ op_seq       \in 0..MaxSeq
    /\ op_val       \in 0..MaxSeq
    /\ op_has_old   \in BOOLEAN
    /\ op_old_slot  \in Slots
    /\ op_old_span  \in 1..2
    /\ op_step      \in 0..2
    /\ op_committed \in BOOLEAN
    /\ o_present    \in [Files -> BOOLEAN]
    /\ o_seq        \in [Files -> 0..MaxSeq]
    /\ o_val        \in [Files -> 0..MaxSeq]
    /\ power        \in {"Up", "Crashed", "Recovered"}

Init ==
    /\ hdr_valid    = [s \in Slots |-> FALSE]
    /\ hdr_file     = [s \in Slots |-> 0]
    /\ hdr_seq      = [s \in Slots |-> 0]
    /\ hdr_span     = [s \in Slots |-> 0]
    /\ hdr_val      = [s \in Slots |-> 0]
    /\ hdr_is_ghost = [s \in Slots |-> FALSE]
    /\ sec0_data    = [s \in Slots |-> 0]
    /\ cont_data    = [s \in Slots |-> 0]
    /\ m_present    = [f \in Files |-> FALSE]
    /\ m_slot       = [f \in Files |-> 0]
    /\ m_span       = [f \in Files |-> 0]
    /\ m_seq        = [f \in Files |-> 0]
    /\ m_val        = [f \in Files |-> 0]
    /\ next_seq     = 1
    /\ op_phase     = "Idle"
    /\ op_file      = 0
    /\ op_target    = 0
    /\ op_span      = 1
    /\ op_seq       = 0
    /\ op_val       = 0
    /\ op_has_old   = FALSE
    /\ op_old_slot  = 0
    /\ op_old_span  = 1
    /\ op_step      = 0
    /\ op_committed = FALSE
    /\ o_present    = [f \in Files |-> FALSE]
    /\ o_seq        = [f \in Files |-> 0]
    /\ o_val        = [f \in Files |-> 0]
    /\ power        = "Up"

-----------------------------------------------------------------------------
(* Slot Occupancy & `find_free_run` [crates/moly-core/src/fs.rs:108-145]   *)
-----------------------------------------------------------------------------

ExtentSlots(start, sp) == {s \in Slots : s >= start /\ s < start + sp}

LiveSlots ==
    UNION {IF m_present[f] THEN ExtentSlots(m_slot[f], m_span[f]) ELSE {} : f \in Files}

IsFreeRun(start, sp) ==
    /\ start + sp <= 6
    /\ ExtentSlots(start, sp) \cap LiveSlots = {}

(* Deterministic first-fit free run matching `find_free_run` [fs.rs:121]   *)
FirstFreeRun(sp) ==
    CHOOSE s \in Slots :
        /\ IsFreeRun(s, sp)
        /\ \A s2 \in Slots : IsFreeRun(s2, sp) => s <= s2

-----------------------------------------------------------------------------
(* Copy-on-Write Multi-Slot `write()` Steps [fs.rs:275-321, 515-593]       *)
-----------------------------------------------------------------------------

StartWrite(f, sp) ==
    /\ power = "Up"
    /\ op_phase = "Idle"
    /\ f \in Files
    /\ sp \in {1, 2}
    /\ next_seq <= MaxSeq
    /\ \E s \in Slots : IsFreeRun(s, sp)
    /\ LET tgt == FirstFreeRun(sp)
       IN /\ op_file'      = f
          /\ op_target'    = tgt
          /\ op_span'      = sp
          /\ op_seq'       = next_seq
          /\ op_val'       = next_seq
          /\ op_has_old'   = m_present[f]
          /\ op_old_slot'  = IF m_present[f] THEN m_slot[f] ELSE 0
          /\ op_old_span'  = IF m_present[f] THEN m_span[f] ELSE 1
          /\ op_step'      = 0
          /\ op_committed' = FALSE
          /\ op_phase'     = IF MODE = "BUGGY_ERASE_OLD_FIRST" /\ m_present[f]
                             THEN "EraseOldBug"
                             ELSE "EraseTarget"
          /\ UNCHANGED <<flashVars, mountVars, specVars>>

(* Negative mode only: erases old extent BEFORE writing new extent!        *)
EraseOldBugStep ==
    /\ power = "Up"
    /\ op_phase = "EraseOldBug"
    /\ LET s == op_old_slot + op_step
       IN /\ hdr_valid'    = [hdr_valid    EXCEPT ![s] = FALSE]
          /\ hdr_file'     = [hdr_file     EXCEPT ![s] = 0]
          /\ hdr_seq'      = [hdr_seq      EXCEPT ![s] = 0]
          /\ hdr_span'     = [hdr_span     EXCEPT ![s] = 0]
          /\ hdr_val'      = [hdr_val      EXCEPT ![s] = 0]
          /\ hdr_is_ghost' = [hdr_is_ghost EXCEPT ![s] = FALSE]
          /\ sec0_data'    = [sec0_data    EXCEPT ![s] = 0]
          /\ cont_data'    = [cont_data    EXCEPT ![s] = 0]
          /\ IF op_step + 1 < op_old_span
             THEN /\ op_step'  = op_step + 1
                  /\ op_phase' = "EraseOldBug"
             ELSE /\ op_step'  = 0
                  /\ op_phase' = "EraseTarget"
          /\ UNCHANGED <<mountVars, op_file, op_target, op_span, op_seq, op_val,
                         op_has_old, op_old_slot, op_old_span, op_committed, specVars>>

(* Step 1: Erase target slots `target .. target+span-1` [fs.rs:280-282]    *)
EraseTargetStep ==
    /\ power = "Up"
    /\ op_phase = "EraseTarget"
    /\ LET s == op_target + op_step
       IN /\ hdr_valid'    = [hdr_valid    EXCEPT ![s] = FALSE]
          /\ hdr_file'     = [hdr_file     EXCEPT ![s] = 0]
          /\ hdr_seq'      = [hdr_seq      EXCEPT ![s] = 0]
          /\ hdr_span'     = [hdr_span     EXCEPT ![s] = 0]
          /\ hdr_val'      = [hdr_val      EXCEPT ![s] = 0]
          /\ hdr_is_ghost' = [hdr_is_ghost EXCEPT ![s] = FALSE]
          /\ sec0_data'    = [sec0_data    EXCEPT ![s] = 0]
          /\ cont_data'    = [cont_data    EXCEPT ![s] = 0]
          /\ IF op_step + 1 < op_span
             THEN /\ op_step'  = op_step + 1
                  /\ op_phase' = "EraseTarget"
             ELSE /\ op_step'  = 0
                  /\ op_phase' = IF MODE = "BUGGY_HEADER_FIRST"
                                 THEN "CommitHdr"
                                 ELSE IF op_span = 2 THEN "WriteCont" ELSE "WriteSec0"
          /\ UNCHANGED <<mountVars, op_file, op_target, op_span, op_seq, op_val,
                         op_has_old, op_old_slot, op_old_span, op_committed, specVars>>

(* Step 2: Write continuation slot payload (`span = 2`) [fs.rs:289-306].   *)
(* Non-deterministically injects a coincidental `MFS2` header signature    *)
(* (`hdr_is_ghost = TRUE`) in continuation slot `target + 1`:              *)
(*   - Its header fields look syntactically valid (`magic`, `version`,     *)
(*     `span=1`, lower `seq`), while `sec0_data[target+1] = 0` (benign     *)
(*     payload does NOT forge a matching 32-bit CRC32 of an uncommitted    *)
(*     file — Pass 1 CRC32 rejects it pre-commit, and Pass 2 descending-   *)
(*     `seq` overlap check rejects any stale lower-seq slot post-commit!). *)
(*   - Explicit boundary documented in README: an adversary who crafts a   *)
(*     self-consistent CRC32-valid `MFS2` image at byte offset 16 KiB and  *)
(*     cuts power BEFORE CommitHeaderStep can mount that payload as a file.*)
WriteContStep(inject_ghost) ==
    /\ power = "Up"
    /\ op_phase = "WriteCont"
    /\ inject_ghost \in BOOLEAN
    /\ LET s == op_target + 1
           ghost_seq == IF op_seq > 1 THEN op_seq - 1 ELSE 0
           do_ghost == inject_ghost /\ ghost_seq > 0
       IN /\ cont_data'    = [cont_data    EXCEPT ![s] = op_val]
          /\ hdr_valid'    = [hdr_valid    EXCEPT ![s] = do_ghost]
          /\ hdr_is_ghost' = [hdr_is_ghost EXCEPT ![s] = do_ghost]
          /\ hdr_file'     = [hdr_file     EXCEPT ![s] = IF do_ghost THEN op_file ELSE 0]
          /\ hdr_seq'      = [hdr_seq      EXCEPT ![s] = IF do_ghost THEN ghost_seq ELSE 0]
          /\ hdr_span'     = [hdr_span     EXCEPT ![s] = IF do_ghost THEN 1 ELSE 0]
          /\ hdr_val'      = [hdr_val      EXCEPT ![s] = IF do_ghost THEN ghost_seq ELSE 0]
          /\ sec0_data'    = [sec0_data    EXCEPT ![s] = 0]
          /\ op_phase'     = "WriteSec0"
          /\ UNCHANGED <<mountVars, op_file, op_target, op_span, op_seq, op_val,
                         op_has_old, op_old_slot, op_old_span, op_step, op_committed, specVars>>

(* Step 3: Write sector 0 payload [HEADER_SIZE..] [fs.rs:308-315]          *)
WriteSec0Step ==
    /\ power = "Up"
    /\ op_phase = "WriteSec0"
    /\ sec0_data' = [sec0_data EXCEPT ![op_target] = op_val]
    /\ op_phase'  = IF MODE = "BUGGY_HEADER_FIRST"
                    THEN IF op_has_old THEN "InvalidateOld" ELSE "Idle"
                    ELSE "CommitHdr"
    /\ IF MODE = "BUGGY_HEADER_FIRST" /\ ~op_has_old
       THEN \* Finished writing in header-first mode with no old extent
            /\ m_present' = [m_present EXCEPT ![op_file] = TRUE]
            /\ m_slot'    = [m_slot    EXCEPT ![op_file] = op_target]
            /\ m_span'    = [m_span    EXCEPT ![op_file] = op_span]
            /\ m_seq'     = [m_seq     EXCEPT ![op_file] = op_seq]
            /\ m_val'     = [m_val     EXCEPT ![op_file] = op_val]
            /\ next_seq'  = op_seq + 1
            /\ o_present' = [o_present EXCEPT ![op_file] = TRUE]
            /\ o_seq'     = [o_seq     EXCEPT ![op_file] = op_seq]
            /\ o_val'     = [o_val     EXCEPT ![op_file] = op_val]
            /\ UNCHANGED <<hdr_valid, hdr_file, hdr_seq, hdr_span, hdr_val, hdr_is_ghost, cont_data,
                           op_file, op_target, op_span, op_seq, op_val,
                           op_has_old, op_old_slot, op_old_span, op_step, op_committed, power>>
       ELSE UNCHANGED <<hdr_valid, hdr_file, hdr_seq, hdr_span, hdr_val, hdr_is_ghost, cont_data,
                        mountVars, op_file, op_target, op_span, op_seq, op_val,
                        op_has_old, op_old_slot, op_old_span, op_step, op_committed, specVars>>

(* Step 4: Commit 128 B CRC32 header LAST at sector 0 offset 0 [fs.rs:317] *)
CommitHeaderStep ==
    /\ power = "Up"
    /\ op_phase = "CommitHdr"
    /\ hdr_valid'    = [hdr_valid    EXCEPT ![op_target] = TRUE]
    /\ hdr_file'     = [hdr_file     EXCEPT ![op_target] = op_file]
    /\ hdr_seq'      = [hdr_seq      EXCEPT ![op_target] = op_seq]
    /\ hdr_span'     = [hdr_span     EXCEPT ![op_target] = op_span]
    /\ hdr_val'      = [hdr_val      EXCEPT ![op_target] = op_val]
    /\ hdr_is_ghost' = [hdr_is_ghost EXCEPT ![op_target] = FALSE]
    /\ op_committed' = TRUE
    /\ IF MODE = "BUGGY_HEADER_FIRST"
       THEN \* Buggy header-first writes payload AFTER committing header!
            /\ op_phase' = IF op_span = 2 THEN "WriteCont" ELSE "WriteSec0"
            /\ UNCHANGED <<sec0_data, cont_data, mountVars, op_file, op_target, op_span,
                           op_seq, op_val, op_has_old, op_old_slot, op_old_span, op_step, specVars>>
       ELSE IF op_has_old
            THEN /\ op_phase' = "InvalidateOld"
                 /\ op_step'  = 0
                 /\ UNCHANGED <<sec0_data, cont_data, mountVars, op_file, op_target, op_span,
                                op_seq, op_val, op_has_old, op_old_slot, op_old_span, specVars>>
            ELSE \* Brand-new file commit complete
                 /\ op_phase'  = "Idle"
                 /\ m_present' = [m_present EXCEPT ![op_file] = TRUE]
                 /\ m_slot'    = [m_slot    EXCEPT ![op_file] = op_target]
                 /\ m_span'    = [m_span    EXCEPT ![op_file] = op_span]
                 /\ m_seq'     = [m_seq     EXCEPT ![op_file] = op_seq]
                 /\ m_val'     = [m_val     EXCEPT ![op_file] = op_val]
                 /\ next_seq'  = op_seq + 1
                 /\ o_present' = [o_present EXCEPT ![op_file] = TRUE]
                 /\ o_seq'     = [o_seq     EXCEPT ![op_file] = op_seq]
                 /\ o_val'     = [o_val     EXCEPT ![op_file] = op_val]
                 /\ UNCHANGED <<sec0_data, cont_data, op_file, op_target, op_span,
                                op_seq, op_val, op_has_old, op_old_slot, op_old_span, op_step, power>>

(* Step 5: Invalidate ALL slots of replaced extent [fs.rs:264-270, 581]    *)
InvalidateOldStep ==
    /\ power = "Up"
    /\ op_phase = "InvalidateOld"
    /\ LET s == op_old_slot + op_step
       IN /\ hdr_valid'    = [hdr_valid    EXCEPT ![s] = FALSE]
          /\ hdr_file'     = [hdr_file     EXCEPT ![s] = 0]
          /\ hdr_seq'      = [hdr_seq      EXCEPT ![s] = 0]
          /\ hdr_span'     = [hdr_span     EXCEPT ![s] = 0]
          /\ hdr_val'      = [hdr_val      EXCEPT ![s] = 0]
          /\ hdr_is_ghost' = [hdr_is_ghost EXCEPT ![s] = FALSE]
          /\ sec0_data'    = [sec0_data    EXCEPT ![s] = 0]
          /\ cont_data'    = [cont_data    EXCEPT ![s] = 0]
          /\ IF op_step + 1 < op_old_span
             THEN /\ op_step'  = op_step + 1
                  /\ op_phase' = "InvalidateOld"
                  /\ UNCHANGED <<mountVars, op_file, op_target, op_span, op_seq, op_val,
                                 op_has_old, op_old_slot, op_old_span, op_committed, specVars>>
             ELSE /\ op_step'   = 0
                  /\ op_phase'  = "Idle"
                  /\ m_present' = [m_present EXCEPT ![op_file] = TRUE]
                  /\ m_slot'    = [m_slot    EXCEPT ![op_file] = op_target]
                  /\ m_span'    = [m_span    EXCEPT ![op_file] = op_span]
                  /\ m_seq'     = [m_seq     EXCEPT ![op_file] = op_seq]
                  /\ m_val'     = [m_val     EXCEPT ![op_file] = op_val]
                  /\ next_seq'  = op_seq + 1
                  /\ o_present' = [o_present EXCEPT ![op_file] = TRUE]
                  /\ o_seq'     = [o_seq     EXCEPT ![op_file] = op_seq]
                  /\ o_val'     = [o_val     EXCEPT ![op_file] = op_val]
                  /\ UNCHANGED <<op_file, op_target, op_span, op_seq, op_val,
                                 op_has_old, op_old_slot, op_old_span, op_committed, power>>

-----------------------------------------------------------------------------
(* Arbitrary Power Loss + Exact 3-Pass `init()` Recovery [fs.rs:353-455]   *)
-----------------------------------------------------------------------------

(* Power drops at ANY point during any Flash operation!                    *)
PowerLoss ==
    /\ power = "Up"
    /\ op_phase /= "Idle"
    /\ power' = "Crashed"
    /\ UNCHANGED <<flashVars, mountVars, opVars, o_present, o_seq, o_val>>

(* Pass 1 candidate predicate [fs.rs:385-402]:                             *)
(* In SAFE (and BUGGY_ERASE_OLD_FIRST), full extent CRC32 must match;      *)
(* also allows testing post-commit Pass 2 descending-`seq` overlap check   *)
(* by letting a committed 2-slot extent's ghost header pass Pass 1 while   *)
(* still requiring Pass 2 to reject it via `occupied`!                     *)
SlotCrcOk(s) ==
    IF hdr_span[s] = 1
    THEN sec0_data[s] = hdr_val[s]
    ELSE IF hdr_span[s] = 2 /\ (s + 1 \in Slots)
    THEN sec0_data[s] = hdr_val[s] /\ cont_data[s + 1] = hdr_val[s]
    ELSE FALSE

GhostInsideCommittedExtent(s) ==
    /\ hdr_is_ghost[s]
    /\ s > 0
    /\ hdr_valid[s - 1]
    /\ ~hdr_is_ghost[s - 1]
    /\ hdr_span[s - 1] = 2
    /\ SlotCrcOk(s - 1)
    /\ hdr_seq[s] < hdr_seq[s - 1]

Pass1Candidate(s) ==
    /\ hdr_valid[s]
    /\ hdr_file[s] \in Files
    /\ hdr_span[s] \in {1, 2}
    /\ s + hdr_span[s] <= 6
    /\ (MODE /= "BUGGY_HEADER_FIRST" => (SlotCrcOk(s) \/ GhostInsideCommittedExtent(s)))

(* Pass 2: Descending-`seq` greedy non-overlapping acceptance [fs.rs:404]  *)
(* Recursive helper scanning seq = q down to 1 (strictly unique seq per    *)
(* committed write, and ghost headers always have lower seq than owner).   *)
RECURSIVE Pass2Accept(_)
Pass2Accept(q) ==
    IF q = 0 THEN {}
    ELSE LET prev == Pass2Accept(q - 1)
             \* Notice: we want DESCENDING order from MaxSeq down to 1!
             \* Let `cur_q = MaxSeq - q + 1` so q=1 processes MaxSeq first,
             \* q=MaxSeq processes seq=1 last!
             cur_q == MaxSeq - q + 1
             occ == UNION {ExtentSlots(s, hdr_span[s]) : s \in prev}
             seen_files == {hdr_file[s] : s \in prev}
             cands == {s \in Slots :
                         /\ Pass1Candidate(s)
                         /\ hdr_seq[s] = cur_q
                         /\ hdr_file[s] \notin seen_files
                         /\ ExtentSlots(s, hdr_span[s]) \cap occ = {}}
         IN IF cands = {} THEN prev
            ELSE LET pick == CHOOSE s \in cands : \A s2 \in cands : s <= s2
                 IN prev \cup {pick}

AcceptedSlots == Pass2Accept(MaxSeq)

(* BootMount executes Pass 1 + Pass 2 + Pass 3 [fs.rs:385-449]             *)
BootMount ==
    /\ power = "Crashed"
    /\ LET acc == AcceptedSlots
           acc_occ == UNION {ExtentSlots(s, hdr_span[s]) : s \in acc}
           max_s == IF acc = {} THEN 0
                    ELSE CHOOSE q \in 1..MaxSeq :
                           (\E s \in acc : hdr_seq[s] = q) /\ (\A s \in acc : hdr_seq[s] <= q)
       IN /\ m_present' = [f \in Files |-> \E s \in acc : hdr_file[s] = f]
          /\ m_slot'    = [f \in Files |->
                             IF \E s \in acc : hdr_file[s] = f
                             THEN CHOOSE s \in acc : hdr_file[s] = f
                             ELSE 0]
          /\ m_span'    = [f \in Files |->
                             IF \E s \in acc : hdr_file[s] = f
                             THEN hdr_span[CHOOSE s \in acc : hdr_file[s] = f]
                             ELSE 0]
          /\ m_seq'     = [f \in Files |->
                             IF \E s \in acc : hdr_file[s] = f
                             THEN hdr_seq[CHOOSE s \in acc : hdr_file[s] = f]
                             ELSE 0]
          /\ m_val'     = [f \in Files |->
                             IF \E s \in acc : hdr_file[s] = f
                             THEN hdr_val[CHOOSE s \in acc : hdr_file[s] = f]
                             ELSE 0]
          /\ next_seq'  = max_s + 1
          \* Pass 3: Reclaim stale/corrupt slots strictly outside acc_occ [fs.rs:427]
          /\ hdr_valid'    = [s \in Slots |-> IF s \notin acc_occ THEN FALSE ELSE hdr_valid[s]]
          /\ hdr_file'     = [s \in Slots |-> IF s \notin acc_occ THEN 0     ELSE hdr_file[s]]
          /\ hdr_seq'      = [s \in Slots |-> IF s \notin acc_occ THEN 0     ELSE hdr_seq[s]]
          /\ hdr_span'     = [s \in Slots |-> IF s \notin acc_occ THEN 0     ELSE hdr_span[s]]
          /\ hdr_val'      = [s \in Slots |-> IF s \notin acc_occ THEN 0     ELSE hdr_val[s]]
          /\ hdr_is_ghost' = [s \in Slots |-> IF s \notin acc_occ THEN FALSE ELSE hdr_is_ghost[s]]
          /\ sec0_data'    = [s \in Slots |-> IF s \notin acc_occ THEN 0     ELSE sec0_data[s]]
          /\ cont_data'    = [s \in Slots |-> IF s \notin acc_occ THEN 0     ELSE cont_data[s]]
          /\ power'        = "Recovered"
          /\ UNCHANGED <<opVars, o_present, o_seq, o_val>>

(* After invariants check the recovered state, sync oracle & resume writes *)
ResumeAfterBoot ==
    /\ power = "Recovered"
    /\ o_present' = m_present
    /\ o_seq'     = m_seq
    /\ o_val'     = m_val
    /\ op_phase'  = "Idle"
    /\ op_file'   = 0
    /\ op_step'   = 0
    /\ op_committed' = FALSE
    /\ power'     = "Up"
    /\ UNCHANGED <<flashVars, mountVars, op_target, op_span, op_seq, op_val,
                   op_has_old, op_old_slot, op_old_span>>

-----------------------------------------------------------------------------
(* Next-State Specification                                                *)
-----------------------------------------------------------------------------

(* Bounded-horizon quiescence once all MaxSeq revisions have completed     *)
DoneQuiescent ==
    /\ power = "Up"
    /\ op_phase = "Idle"
    /\ next_seq > MaxSeq
    /\ UNCHANGED vars

Next ==
    \/ \E f \in Files, sp \in {1, 2} : StartWrite(f, sp)
    \/ EraseOldBugStep
    \/ EraseTargetStep
    \/ \E g \in BOOLEAN : WriteContStep(g)
    \/ WriteSec0Step
    \/ CommitHeaderStep
    \/ InvalidateOldStep
    \/ PowerLoss
    \/ BootMount
    \/ ResumeAfterBoot
    \/ DoneQuiescent

Spec == Init /\ [][Next]_vars

-----------------------------------------------------------------------------
(* Crash-Consistency Safety Invariants                                     *)
-----------------------------------------------------------------------------

(* 1. Crash Atomicity: After ANY mid-write PowerLoss + BootMount, every    *)
(*    file is recovered intact as EITHER its exact pre-op committed        *)
(*    revision OR (for op_file if header committed) its exact new revision,*)
(*    AND its physical payload sectors on Flash strictly match `m_val`!    *)
CrashAtomicity ==
    (power = "Recovered") =>
      \A f \in Files :
        /\ IF f /= op_file
           THEN \* Untouched file is 100% preserved
                /\ m_present[f] = o_present[f]
                /\ m_present[f] => (m_seq[f] = o_seq[f] /\ m_val[f] = o_val[f])
           ELSE \* File being written is either old revision OR intact new revision
                \/ (m_present[f] = o_present[f]
                    /\ (m_present[f] => (m_seq[f] = o_seq[f] /\ m_val[f] = o_val[f])))
                \/ (op_committed
                    /\ m_present[f] = TRUE
                    /\ m_seq[f] = op_seq
                    /\ m_val[f] = op_val)
        /\ \* Every mounted file's actual Flash payload sectors MUST be intact!
           m_present[f] => SlotCrcOk(m_slot[f])

(* 2. No Live Overlap:                                                     *)
(*    (a) No two mounted files ever share a physical Flash slot;           *)
(*    (b) During any COW target write (before InvalidateOld), the target   *)
(*        extent NEVER overlaps any live committed extent!                 *)
NoLiveOverlap ==
    /\ \A f1, f2 \in Files :
         (f1 /= f2 /\ m_present[f1] /\ m_present[f2])
           => (ExtentSlots(m_slot[f1], m_span[f1]) \cap ExtentSlots(m_slot[f2], m_span[f2]) = {})
    /\ (power = "Up" /\ op_phase \in {"EraseTarget", "WriteCont", "WriteSec0", "CommitHdr"})
         => (ExtentSlots(op_target, op_span) \cap LiveSlots = {})

(* 3. No Ghost Header: An adversarial ghost header written inside a        *)
(*    continuation slot is NEVER mounted as a live file header!            *)
NoGhostHeader ==
    \A f \in Files : m_present[f] => (~hdr_is_ghost[m_slot[f]])

=============================================================================
