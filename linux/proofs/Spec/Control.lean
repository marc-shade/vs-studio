/-! When a fader or a knob of the mixer (an Akai MIDImix) may set the recorder's
value: `takes_over` of vs-engine. crates/vs-engine/tests/model.rs compares it for
every position and every value. -/

def distance (a b : Nat) : Nat := (a - b) + (b - a)

/-- For this long after a control set a value, it goes on setting it. -/
def grip : Nat := 500

/-- The control goes from `before` to `now`; the recorder has `there`. `since` is
how many milliseconds ago this control set this same value, if it ever did. -/
def takesOver (since : Option Nat) (before now there : Nat) : Bool :=
  since.any (· < grip) || (min before now ≤ there && there ≤ max before now)
