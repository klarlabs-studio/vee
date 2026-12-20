pub fn relay(trail: &str) -> String {
    crate::ledger::tally(&format!("bridge <- {trail}"))
}
