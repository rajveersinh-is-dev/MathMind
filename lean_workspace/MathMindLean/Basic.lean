namespace MathMindLean

theorem add_zero_right (n : Nat) : n + 0 = n := by
  exact Nat.add_zero n

theorem zero_add_left (n : Nat) : 0 + n = n := by
  exact Nat.zero_add n

theorem mul_comm_nat (a b : Nat) : a * b = b * a := by
  exact Nat.mul_comm a b

theorem add_assoc_nat (a b c : Nat) : (a + b) + c = a + (b + c) := by
  exact Nat.add_assoc a b c

end MathMindLean
