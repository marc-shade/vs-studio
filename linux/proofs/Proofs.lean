import Spec.Control
import Spec.Record

theorem control_never_jumps (since : Option Nat) (before now there : Nat)
    (free : ∀ ago, since = some ago → grip ≤ ago)
    (sets : takesOver since before now there = true) :
    distance there now ≤ distance before now := by
  have loose : since.any (· < grip) = false := by
    cases since with
    | none => rfl
    | some ago => simpa using free ago rfl
  simp only [takesOver, loose, Bool.false_or, Bool.and_eq_true, decide_eq_true_eq] at sets
  unfold distance
  omega

theorem recording_only_as_agreed (k : Known) (asked : BitVec 16)
    (sent : records k asked = true) :
    asked ≠ 0 ∧ (∀ track, k.armed.getLsbD track = asked.getLsbD track) ∧
    ∃ ago, k.age = some ago ∧ ago < 3000 := by
  simp only [records, Bool.and_eq_true, beq_iff_eq, bne_iff_ne, Option.any_eq_true,
    fresh] at sent
  obtain ⟨⟨⟨⟨_, some⟩, _⟩, ago, age, young⟩, same⟩ := sent
  exact ⟨some, fun _ => by rw [same], ago, age, of_decide_eq_true young⟩
