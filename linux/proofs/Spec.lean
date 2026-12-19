import Spec.Control
import Spec.Record

/-! The rules of VS Studio that have to hold in every case. They are Marc's: an
agent proves them in Proofs.lean and does not change them. -/

/-- A control that did not set this value in the last half second never changes
it by more than the control itself was just moved. So no level jumps. -/
theorem control_never_jumps (since : Option Nat) (before now there : Nat)
    (free : ∀ ago, since = some ago → grip ≤ ago)
    (sets : takesOver since before now there = true) :
    distance there now ≤ distance before now := sorry

/-- Recording is sent only for tracks that the user agreed to, all of them and no
others, on a reading of the recorder that is at most three seconds old. -/
theorem recording_only_as_agreed (k : Known) (asked : BitVec 16)
    (sent : records k asked = true) :
    asked ≠ 0 ∧ (∀ track, k.armed.getLsbD track = asked.getLsbD track) ∧
    ∃ ago, k.age = some ago ∧ ago < 3000 := sorry
