//! Operator-only synthetic bank movement. Uses the same CardLab ledger, not an
//! external bank, wallet credit, user consent or proof of real settlement.
use super::*;
use crate::banking::{Direction, Gateway, Instruction, Outcome, Role, Route};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BankRecord {
    pub instruction: Instruction,
    pub outcome: Outcome,
    pub at: i64,
}

impl CardLab {
    /// The caller is a trusted local operator; never expose as a customer route.
    /// The instruction reference is immutable and permanently bound to its terms.
    pub fn bank_instruction(&mut self, i: &Instruction) -> Result<BankRecord, Fault> {
        i.validate()?;
        if i.tenant != TENANT
            || i.provider != "sandbox-virtual"
            || !matches!(i.beneficiary.as_str(), "virtual-alice" | "virtual-bob")
        {
            return Err(Fault::Forbidden);
        }
        amount(i.amount)?;
        if let Some(old) = self.bank_records.get(&i.reference) {
            return if &old.instruction == i {
                Ok(old.clone())
            } else {
                Err(Fault::Conflict)
            };
        }
        capacity(self.bank_records.len())?;
        let gateway = Gateway::new(vec![Route {
            tenant: TENANT.into(),
            provider: "sandbox-virtual".into(),
            capabilities: [Direction::Deposit, Direction::Withdrawal]
                .into_iter()
                .collect(),
            priority: 0,
            min: 1,
            max: MAX_AMOUNT,
            enabled: true,
        }])?;
        gateway.dispatch(Role::BankDispatch, i)?;
        // A withdrawal credits the card; deposit debits it into the bank reserve.
        // Both are blocked for frozen accounts. This is not a wallet funding API.
        self.security_gate(&i.beneficiary, "bank_instruction", &i.reference, i.amount)?;
        let mut next = self.bank.clone();
        let (src, dst) = match i.direction {
            Direction::Deposit => (i.beneficiary.as_str(), "virtual-reserve"),
            Direction::Withdrawal => ("virtual-reserve", i.beneficiary.as_str()),
        };
        let (total, count) = self.recent_bank_debits(&i.beneficiary);
        let (mut used, mut operations) = (total, count);
        for o in self.ops.values().filter(|o| {
            o.source_account == i.beneficiary.as_str()
                && matches!(o.public.state, State::Paid | State::Settled)
                && o.finalized.is_some_and(|t| t > self.now - 86400)
        }) {
            used += o.public.total;
            operations += 1;
        }
        let outcome = if i.direction == Direction::Deposit
            && (used + i.amount > COMBINED || operations >= 20)
        {
            Outcome::Failed
        } else {
            match next.post(src, dst, i.amount) {
                Ok(()) => {
                    next.audit()?;
                    self.bank = next;
                    Outcome::Settled
                }
                Err(Error::InsufficientFunds) => Outcome::Failed,
                Err(e) => return Err(e.into()),
            }
        };
        let record = BankRecord {
            instruction: i.clone(),
            outcome,
            at: self.now,
        };
        self.bank_records
            .insert(i.reference.clone(), record.clone());
        Ok(record)
    }
    pub fn bank_status(&self, reference: &str) -> Option<BankRecord> {
        self.bank_records.get(reference).cloned()
    }
    pub(super) fn recent_bank_debits(&self, account: &str) -> (i64, usize) {
        self.bank_records
            .values()
            .filter(|r| {
                r.outcome == Outcome::Settled
                    && r.instruction.direction == Direction::Deposit
                    && r.instruction.beneficiary.as_str() == account
                    && r.at > self.now - 86400
            })
            .fold((0, 0), |(n, c), r| (n + r.instruction.amount, c + 1))
    }
}
