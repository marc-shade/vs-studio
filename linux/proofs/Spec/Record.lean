/-! When recording is sent: `may_record` of vs-engine and the reading of the
tracks before it. crates/vs-engine/tests/model.rs compares them with the engine. -/

/-- For this long, a reading of which tracks are armed is good enough. -/
def fresh : Nat := 3000

/-- What the engine knows when it is asked to record. Bit 0 of a set is track 1. -/
structure Known where
  online : Bool
  /-- Milliseconds since every track's status was read, if it was. -/
  age : Option Nat
  /-- The recorder is busy with a change of its audio. -/
  editing : Bool
  armed : BitVec 16

/-- `asked` are the tracks that the user agreed to record over. -/
def records (k : Known) (asked : BitVec 16) : Bool :=
  !k.editing && asked != 0 && k.online && k.age.any (· < fresh) && asked == k.armed
