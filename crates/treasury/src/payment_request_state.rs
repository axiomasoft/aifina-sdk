//! Payment request lifecycle state enumeration shared by host services and pure forecasting.

use serde::{Deserialize, Serialize};

/// States persisted in `trs_payment_request`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PaymentRequestState {
    /// Awaiting admission.
    Draft,
    /// Independent confirmation of changed bank details is pending.
    BecHold,
    /// Blocked by the budget limit.
    EscalatedCfo,
    /// Budget reserved in full.
    ApprovedInCalendar,
    /// Some reserved cash has settled.
    PartiallyPaid,
    /// The entire commitment has settled.
    Paid,
    /// Remaining commitment released.
    Cancelled,
}
