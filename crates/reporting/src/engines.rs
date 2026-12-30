//! Pure 1C-standard analytical report calculation engines (`Trial Balance / OSV`,
//! `Account Card` with signed `DrilldownUri`, and `P&L Summary`).
//! Strictly zero DB/HTTP/Tokio dependencies and zero floating-point arithmetic.

use std::collections::{BTreeMap, BTreeSet};

use aifina_sdk_domain::{AccountKind, AccountRecord, JournalEntrySummary};
use erp_sdk_core::{
    ActorId, BusinessDate, CurrencyCode, DateRange, DocumentId, Money, OrgId, ProblemDetails,
};
use erp_sdk_workflow::PostingSide;
use serde::{Deserialize, Serialize};

use crate::{DrilldownPayload, DrilldownScope, DrilldownUri};

/// Single account row in an Opening / Turnover / Closing Trial Balance (`OSV`) report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OsvRow {
    /// Chart-of-accounts code.
    pub account_code: String,
    /// Reporting currency.
    pub currency: CurrencyCode,
    /// Opening debit balance (non-negative).
    pub opening_debit: Money,
    /// Opening credit balance (non-negative).
    pub opening_credit: Money,
    /// Debit turnover during `[from_date, to_date]`.
    pub period_debit: Money,
    /// Credit turnover during `[from_date, to_date]`.
    pub period_credit: Money,
    /// Closing debit balance (non-negative).
    pub closing_debit: Money,
    /// Closing credit balance (non-negative).
    pub closing_credit: Money,
}

/// Complete Trial Balance (`OSV`) report across `[from_date, to_date]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OsvReport {
    /// Inclusive period start.
    pub from_date: BusinessDate,
    /// Inclusive period end.
    pub to_date: BusinessDate,
    /// Functional currency.
    pub currency: CurrencyCode,
    /// Sorted account rows.
    pub rows: Vec<OsvRow>,
    /// Total opening debits across all accounts.
    pub total_opening_debit: Money,
    /// Total opening credits across all accounts.
    pub total_opening_credit: Money,
    /// Total period debits across all accounts.
    pub total_period_debit: Money,
    /// Total period credits across all accounts.
    pub total_period_credit: Money,
    /// Total closing debits across all accounts.
    pub total_closing_debit: Money,
    /// Total closing credits across all accounts.
    pub total_closing_credit: Money,
    /// `true` strictly when opening, period, and closing debit totals equal credit totals.
    pub is_balanced: bool,
}

fn checked_money(minor: i128, currency: CurrencyCode) -> Result<Money, ProblemDetails> {
    let m64 = i64::try_from(minor).map_err(|_| {
        ProblemDetails::from_code("aifina.money.overflow", "report total exceeds i64")
            .with_status(422)
    })?;
    Money::new(m64, currency).map_err(|e| {
        ProblemDetails::from_code("aifina.money.invalid", e.to_string()).with_status(422)
    })
}

fn split_signed(net: i128, currency: CurrencyCode) -> Result<(Money, Money), ProblemDetails> {
    if net >= 0 {
        Ok((checked_money(net, currency)?, Money::zero(currency)))
    } else {
        let abs = net.checked_neg().ok_or_else(|| {
            ProblemDetails::from_code("aifina.money.overflow", "cannot negate i128::MIN")
                .with_status(422)
        })?;
        Ok((Money::zero(currency), checked_money(abs, currency)?))
    }
}

fn checked_add_i128(a: &mut i128, b: i64) -> Result<(), ProblemDetails> {
    *a = a.checked_add(i128::from(b)).ok_or_else(|| {
        ProblemDetails::from_code("aifina.money.overflow", "report accumulation overflow")
            .with_status(422)
    })?;
    Ok(())
}

/// Computes a full Opening / Turnover / Closing Trial Balance (`OSV`) for `currency`.
pub fn build_trial_balance_osv(
    entries: &[JournalEntrySummary],
    from_date: BusinessDate,
    to_date: BusinessDate,
    currency: CurrencyCode,
) -> Result<OsvReport, ProblemDetails> {
    if from_date > to_date {
        return Err(ProblemDetails::from_code(
            "aifina.reporting.invalid_period",
            format!("from_date {from_date} > to_date {to_date}"),
        )
        .with_status(422));
    }

    // (opening_signed, period_debit, period_credit)
    let mut accs: BTreeMap<String, (i128, i128, i128)> = BTreeMap::new();

    for entry in entries {
        if entry.economic_date > to_date {
            continue;
        }
        for leg in &entry.legs {
            if leg.amount.currency != currency {
                continue;
            }
            let slot = accs.entry(leg.account_code.clone()).or_insert((0, 0, 0));
            if entry.economic_date < from_date {
                match leg.side {
                    PostingSide::Debit => checked_add_i128(&mut slot.0, leg.amount.minor)?,
                    PostingSide::Credit => {
                        slot.0 = slot.0.checked_sub(i128::from(leg.amount.minor)).ok_or_else(
                            || {
                                ProblemDetails::from_code(
                                    "aifina.money.overflow",
                                    "opening underflow",
                                )
                                .with_status(422)
                            },
                        )?;
                    }
                }
            } else {
                match leg.side {
                    PostingSide::Debit => checked_add_i128(&mut slot.1, leg.amount.minor)?,
                    PostingSide::Credit => checked_add_i128(&mut slot.2, leg.amount.minor)?,
                }
            }
        }
    }

    let mut rows = Vec::with_capacity(accs.len());
    let mut tot_od: i128 = 0;
    let mut tot_oc: i128 = 0;
    let mut tot_pd: i128 = 0;
    let mut tot_pc: i128 = 0;
    let mut tot_cd: i128 = 0;
    let mut tot_cc: i128 = 0;

    for (code, (opening_net, p_debit, p_credit)) in accs {
        let closing_net = opening_net
            .checked_add(p_debit)
            .and_then(|v| v.checked_sub(p_credit))
            .ok_or_else(|| {
                ProblemDetails::from_code("aifina.money.overflow", "closing balance overflow")
                    .with_status(422)
            })?;
        let (opening_debit, opening_credit) = split_signed(opening_net, currency)?;
        let (closing_debit, closing_credit) = split_signed(closing_net, currency)?;
        let period_debit = checked_money(p_debit, currency)?;
        let period_credit = checked_money(p_credit, currency)?;

        checked_add_i128(&mut tot_od, opening_debit.minor)?;
        checked_add_i128(&mut tot_oc, opening_credit.minor)?;
        checked_add_i128(&mut tot_pd, period_debit.minor)?;
        checked_add_i128(&mut tot_pc, period_credit.minor)?;
        checked_add_i128(&mut tot_cd, closing_debit.minor)?;
        checked_add_i128(&mut tot_cc, closing_credit.minor)?;

        rows.push(OsvRow {
            account_code: code,
            currency,
            opening_debit,
            opening_credit,
            period_debit,
            period_credit,
            closing_debit,
            closing_credit,
        });
    }

    let is_balanced = tot_od == tot_oc && tot_pd == tot_pc && tot_cd == tot_cc;
    Ok(OsvReport {
        from_date,
        to_date,
        currency,
        rows,
        total_opening_debit: checked_money(tot_od, currency)?,
        total_opening_credit: checked_money(tot_oc, currency)?,
        total_period_debit: checked_money(tot_pd, currency)?,
        total_period_credit: checked_money(tot_pc, currency)?,
        total_closing_debit: checked_money(tot_cd, currency)?,
        total_closing_credit: checked_money(tot_cc, currency)?,
        is_balanced,
    })
}

/// Single chronological line inside an Account Card (`Карточка счёта`) report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountCardLine {
    /// Posting economic date.
    pub economic_date: BusinessDate,
    /// Journal entry ID.
    pub journal_entry_id: String,
    /// Source business document ID.
    pub source_document_id: DocumentId,
    /// Counterpart accounts appearing on the opposite side of the same entry.
    pub counterpart_accounts: Vec<String>,
    /// Debit amount on this account.
    pub debit: Money,
    /// Credit amount on this account.
    pub credit: Money,
    /// Running signed net balance (`debits - credits`) after this line.
    pub running_balance: Money,
    /// Line memo text.
    pub memo: String,
    /// Optional signed tamper-evident drilldown URI pointing to this entry's contributing legs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drilldown_uri: Option<String>,
}

/// Account Card report for one account across `[from_date, to_date]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountCardReport {
    /// Target account code.
    pub account_code: String,
    /// Reporting currency.
    pub currency: CurrencyCode,
    /// Inclusive start date.
    pub from_date: BusinessDate,
    /// Inclusive end date.
    pub to_date: BusinessDate,
    /// Opening signed balance strictly before `from_date`.
    pub opening_balance: Money,
    /// Chronological movement lines.
    pub lines: Vec<AccountCardLine>,
    /// Closing signed balance as of `to_date`.
    pub closing_balance: Money,
}

/// Optional caller/signing context for embedding signed [`DrilldownUri`] tokens in Account Card rows.
#[derive(Debug, Clone)]
pub struct DrilldownSigningContext<'a> {
    /// Owning organization ID.
    pub org_id: OrgId,
    /// Authenticated caller actor ID.
    pub actor_id: ActorId,
    /// Logical book identifier (e.g. `"statutory"`).
    pub book: &'a str,
    /// HMAC-SHA256 signing key.
    pub signing_key: &'a [u8; 32],
}

/// Builds a chronological Account Card report with running balance and optional signed drilldown URIs.
pub fn build_account_card(
    entries: &[JournalEntrySummary],
    account_code: &str,
    from_date: BusinessDate,
    to_date: BusinessDate,
    currency: CurrencyCode,
    drilldown: Option<&DrilldownSigningContext<'_>>,
) -> Result<AccountCardReport, ProblemDetails> {
    if from_date > to_date {
        return Err(ProblemDetails::from_code(
            "aifina.reporting.invalid_period",
            format!("from_date {from_date} > to_date {to_date}"),
        )
        .with_status(422));
    }

    let mut sorted: Vec<&JournalEntrySummary> = entries.iter().collect();
    sorted.sort_by(|a, b| {
        a.economic_date
            .cmp(&b.economic_date)
            .then_with(|| a.journal_entry_id.as_str().cmp(b.journal_entry_id.as_str()))
    });

    let mut running: i128 = 0;
    let mut opening: i128 = 0;
    let mut lines = Vec::new();
    let mut seq: u64 = 0;

    for entry in sorted {
        seq = seq.saturating_add(1);
        if entry.economic_date > to_date {
            continue;
        }
        let matching: Vec<_> = entry
            .legs
            .iter()
            .filter(|l| l.account_code == account_code && l.amount.currency == currency)
            .collect();
        if matching.is_empty() {
            continue;
        }
        if entry.economic_date < from_date {
            for leg in matching {
                match leg.side {
                    PostingSide::Debit => checked_add_i128(&mut opening, leg.amount.minor)?,
                    PostingSide::Credit => {
                        opening = opening
                            .checked_sub(i128::from(leg.amount.minor))
                            .ok_or_else(|| {
                                ProblemDetails::from_code(
                                    "aifina.money.overflow",
                                    "opening underflow",
                                )
                                .with_status(422)
                            })?;
                    }
                }
            }
            running = opening;
            continue;
        }

        let mut line_dr: i128 = 0;
        let mut line_cr: i128 = 0;
        let mut line_ids = BTreeSet::new();
        let mut first_memo = String::new();
        for leg in matching {
            line_ids.insert(leg.line_id.clone());
            if first_memo.is_empty() {
                first_memo.clone_from(&leg.memo);
            }
            match leg.side {
                PostingSide::Debit => checked_add_i128(&mut line_dr, leg.amount.minor)?,
                PostingSide::Credit => checked_add_i128(&mut line_cr, leg.amount.minor)?,
            }
        }
        let opposite_side = if line_dr > 0 && line_cr == 0 {
            Some(PostingSide::Credit)
        } else if line_cr > 0 && line_dr == 0 {
            Some(PostingSide::Debit)
        } else {
            None
        };
        let mut counterparts: Vec<String> = entry
            .legs
            .iter()
            .filter(|l| {
                l.account_code != account_code
                    && opposite_side.is_none_or(|side| l.side == side)
            })
            .map(|l| l.account_code.clone())
            .collect();
        counterparts.sort();
        counterparts.dedup();

        running = running
            .checked_add(line_dr)
            .and_then(|v| v.checked_sub(line_cr))
            .ok_or_else(|| {
                ProblemDetails::from_code("aifina.money.overflow", "running balance overflow")
                    .with_status(422)
            })?;

        let drilldown_uri = if let Some(dc) = drilldown {
            let period = DateRange::new(from_date, to_date).map_err(|e| {
                ProblemDetails::from_code("aifina.reporting.invalid_period", e.to_string())
                    .with_status(422)
            })?;
            let payload = DrilldownPayload {
                scope: DrilldownScope {
                    org_id: dc.org_id.clone(),
                    actor_id: dc.actor_id.clone(),
                    book: dc.book.to_owned(),
                    account_code: account_code.to_owned(),
                    currency,
                    period,
                },
                pinned_watermark: seq.to_string(),
                line_ids,
            };
            Some(DrilldownUri::encode_and_sign(&payload, dc.signing_key)?)
        } else {
            None
        };

        lines.push(AccountCardLine {
            economic_date: entry.economic_date,
            journal_entry_id: entry.journal_entry_id.to_string(),
            source_document_id: entry.source_document_id.clone(),
            counterpart_accounts: counterparts,
            debit: checked_money(line_dr, currency)?,
            credit: checked_money(line_cr, currency)?,
            running_balance: checked_money(running, currency)?,
            memo: first_memo,
            drilldown_uri,
        });
    }

    Ok(AccountCardReport {
        account_code: account_code.to_owned(),
        currency,
        from_date,
        to_date,
        opening_balance: checked_money(opening, currency)?,
        lines,
        closing_balance: checked_money(running, currency)?,
    })
}

/// Simplified Profit & Loss summary computed strictly from `AccountKind::{Revenue, Expense}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PnlSummary {
    /// Period start.
    pub from_date: BusinessDate,
    /// Period end.
    pub to_date: BusinessDate,
    /// Reporting currency.
    pub currency: CurrencyCode,
    /// Total net credit balance across revenue accounts.
    pub revenue: Money,
    /// Total net debit balance across expense accounts.
    pub expenses: Money,
    /// Net income (`revenue - expenses`).
    pub net_income: Money,
}

/// Computes a P&L summary over `[from_date, to_date]` using the chart-of-accounts classification.
pub fn build_pnl_summary(
    accounts: &[AccountRecord],
    entries: &[JournalEntrySummary],
    from_date: BusinessDate,
    to_date: BusinessDate,
    currency: CurrencyCode,
) -> Result<PnlSummary, ProblemDetails> {
    if from_date > to_date {
        return Err(ProblemDetails::from_code(
            "aifina.reporting.invalid_period",
            format!("from_date {from_date} > to_date {to_date}"),
        )
        .with_status(422));
    }
    let kind_map: BTreeMap<&str, AccountKind> = accounts
        .iter()
        .map(|a| (a.code.as_str(), a.kind))
        .collect();
    let mut revenue: i128 = 0;
    let mut expenses: i128 = 0;
    for entry in entries {
        if entry.economic_date < from_date || entry.economic_date > to_date {
            continue;
        }
        for leg in &entry.legs {
            if leg.amount.currency != currency {
                continue;
            }
            match kind_map.get(leg.account_code.as_str()) {
                Some(AccountKind::Revenue) => match leg.side {
                    PostingSide::Credit => checked_add_i128(&mut revenue, leg.amount.minor)?,
                    PostingSide::Debit => {
                        revenue = revenue
                            .checked_sub(i128::from(leg.amount.minor))
                            .ok_or_else(|| {
                                ProblemDetails::from_code(
                                    "aifina.money.overflow",
                                    "revenue underflow",
                                )
                                .with_status(422)
                            })?;
                    }
                },
                Some(AccountKind::Expense) => match leg.side {
                    PostingSide::Debit => checked_add_i128(&mut expenses, leg.amount.minor)?,
                    PostingSide::Credit => {
                        expenses = expenses
                            .checked_sub(i128::from(leg.amount.minor))
                            .ok_or_else(|| {
                                ProblemDetails::from_code(
                                    "aifina.money.overflow",
                                    "expense underflow",
                                )
                                .with_status(422)
                            })?;
                    }
                },
                _ => {}
            }
        }
    }
    let net_income = revenue.checked_sub(expenses).ok_or_else(|| {
        ProblemDetails::from_code("aifina.money.overflow", "net income underflow").with_status(422)
    })?;
    Ok(PnlSummary {
        from_date,
        to_date,
        currency,
        revenue: checked_money(revenue, currency)?,
        expenses: checked_money(expenses, currency)?,
        net_income: checked_money(net_income, currency)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aifina_sdk_domain::ids::{AccountId, JournalEntryId};
    use erp_sdk_core::PrefixedUlid;
    use erp_sdk_workflow::LedgerLeg;

    #[test]
    fn osv_account_card_drilldown_and_pnl_compute_exact_totals()
    -> Result<(), Box<dyn std::error::Error>> {
        let d0 = BusinessDate::new(2026, 4, 1)?;
        let d1 = BusinessDate::new(2026, 5, 1)?;
        let d2 = BusinessDate::new(2026, 5, 31)?;
        let doc1 = DocumentId::from_parts(1, 0, 1);
        let doc2 = DocumentId::from_parts(1, 0, 2);

        let entries = vec![
            JournalEntrySummary {
                journal_entry_id: JournalEntryId::from_parts(1, 0, 1),
                source_document_id: doc1.clone(),
                economic_date: d0,
                reversal_of: None,
                legs: vec![
                    LedgerLeg {
                        line_id: PrefixedUlid::from_parts("jln", 1, 0, 1)?,
                        account_code: "51".to_owned(),
                        side: PostingSide::Debit,
                        amount: Money::new(100_000, CurrencyCode::USD)?,
                        memo: "Opening cash".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                    LedgerLeg {
                        line_id: PrefixedUlid::from_parts("jln", 1, 0, 2)?,
                        account_code: "80".to_owned(),
                        side: PostingSide::Credit,
                        amount: Money::new(100_000, CurrencyCode::USD)?,
                        memo: "Equity".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                ],
            },
            JournalEntrySummary {
                journal_entry_id: JournalEntryId::from_parts(1, 0, 2),
                source_document_id: doc2,
                economic_date: d1,
                reversal_of: None,
                legs: vec![
                    LedgerLeg {
                        line_id: PrefixedUlid::from_parts("jln", 1, 0, 3)?,
                        account_code: "62".to_owned(),
                        side: PostingSide::Debit,
                        amount: Money::new(50_000, CurrencyCode::USD)?,
                        memo: "Sale".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                    LedgerLeg {
                        line_id: PrefixedUlid::from_parts("jln", 1, 0, 4)?,
                        account_code: "90.01".to_owned(),
                        side: PostingSide::Credit,
                        amount: Money::new(50_000, CurrencyCode::USD)?,
                        memo: "Revenue".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                ],
            },
        ];

        let osv = build_trial_balance_osv(&entries, d1, d2, CurrencyCode::USD)?;
        assert!(osv.is_balanced);
        assert_eq!(osv.total_opening_debit.minor, 100_000);
        assert_eq!(osv.total_period_debit.minor, 50_000);
        assert_eq!(osv.total_closing_debit.minor, 150_000);

        let key = [11u8; 32];
        let dc = DrilldownSigningContext {
            org_id: OrgId::from_parts(1, 0, 1),
            actor_id: ActorId::from_parts(1, 0, 2),
            book: "statutory",
            signing_key: &key,
        };
        let card = build_account_card(&entries, "62", d1, d2, CurrencyCode::USD, Some(&dc))?;
        assert_eq!(card.lines.len(), 1);
        assert_eq!(card.lines[0].counterpart_accounts, vec!["90.01"]);
        assert_eq!(card.closing_balance.minor, 50_000);
        let uri = card.lines[0]
            .drilldown_uri
            .as_deref()
            .ok_or("missing drilldown uri")?;
        let verified = DrilldownUri::verify_and_decode(uri, &key)?;
        assert_eq!(verified.scope.account_code, "62");

        let accounts = vec![AccountRecord {
            account_id: AccountId::from_parts(1, 0, 1),
            code: "90.01".to_owned(),
            title: "Revenue".to_owned(),
            kind: AccountKind::Revenue,
            dimension_keys: vec![],
            postable: true,
        }];
        let pnl = build_pnl_summary(&accounts, &entries, d1, d2, CurrencyCode::USD)?;
        assert_eq!(pnl.revenue.minor, 50_000);
        assert_eq!(pnl.expenses.minor, 0);
        assert_eq!(pnl.net_income.minor, 50_000);
        Ok(())
    }
}
