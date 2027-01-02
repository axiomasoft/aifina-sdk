//! Backend-agnostic Compliance Test Suite executed identically against:
//! 1. `aifina-sdk-testing` in-memory sandbox
//! 2. Real encrypted SQLite 3.54 STRICT (`SqliteLifecycleHost`)
//! 3. Ephemeral Docker PostgreSQL 19 with 8-GUC tenant prologue and paired `FORCE RLS`.

use std::collections::BTreeMap;
use std::sync::Arc;

use aifina_sdk_domain::ids::CatalogEntryId;
use aifina_sdk_domain::ids::{AccountId, ItemSkuId, WarehouseId};
use aifina_sdk_domain::{
    AccountKind, AccountPlanPort, AccountRecord, AccumulationBalanceQuery,
    AccumulationRegisterPort, AccumulationTurnoverQuery, CalculationRegisterPort,
    CalculationRegisterRecord, CatalogEntry, CatalogQuery, ContractRecord, CurrencyRatePort,
    CurrencyRateRecord, CustomCatalogPort, DirectionRecord, DocumentDerivationLink,
    DocumentDerivationPort, DocumentDraft, DocumentRecord, DocumentStatusTransition,
    DocumentStorePort, DomainTxManagerPort, InfoRegisterPort, InfoRegisterQuery,
    JournalPostRequest, LedgerPostingPort, OrgDirectoryPort, OrgRecord, OutboxPublisherPort,
    PartyDirectoryPort, PartyKind, PartyRecord, PostingTransaction, PrintFormPort,
    PrintRenderRequest, ReportCellValue, ReportQueryPort, ReportQueryRequest, SettingsStorePort,
    StockCatalogPort, StockItemRecord, WarehouseRecord,
};
use aifina_sdk_metadata::PrintOutputFormat;
use aifina_sdk_workflow::{
    AccumulationDelta, DocumentStatus, InfoRegisterWrite, LedgerLeg, PostingSide, RegisterSign,
};
use erp_sdk_core::{
    BusinessDate, CurrencyCode, DocumentId, EventEnvelope, EventId, EventKind, EventMetadata,
    Money, PageRequest, PartyId, ProblemDetails, QtyMicro, RationalRate, TenantCtx,
};
use erp_sdk_ports::BoxFuture;
use serde_json::json;

/// Backend-specific probe for committed outbox rows in the supplied organization.
pub type OutboxCount =
    dyn for<'a> Fn(&'a TenantCtx) -> BoxFuture<'a, Result<u64, ProblemDetails>> + Send + Sync;

/// Complete bundle of writable/queryable domain ports verified by [`run_domain_ports_compliance_suite`].
pub struct ComplianceSuitePorts {
    /// Custom catalog port (CRUD + hierarchy + owner queries).
    pub custom_catalogs: Arc<dyn CustomCatalogPort>,
    /// Document store port.
    pub documents: Arc<dyn DocumentStorePort>,
    /// Ledger posting port.
    pub ledger: Arc<dyn LedgerPostingPort>,
    /// Accumulation register port.
    pub accumulation_registers: Arc<dyn AccumulationRegisterPort>,
    /// Bitemporal information register port.
    pub info_registers: Arc<dyn InfoRegisterPort>,
    /// Calculation register port.
    pub calculation_registers: Arc<dyn CalculationRegisterPort>,
    /// Versioned organization settings store port.
    pub settings: Arc<dyn SettingsStorePort>,
    /// Document derivation / journal link port.
    pub derivations: Arc<dyn DocumentDerivationPort>,
    /// Durable outbox publisher port.
    pub outbox: Arc<dyn OutboxPublisherPort>,
    /// Reads the actual committed count independently of transaction receipts.
    pub outbox_count: Arc<OutboxCount>,
    /// Atomic transaction manager port (`DomainTx` / `PostingTransaction`).
    pub tx_manager: Arc<dyn DomainTxManagerPort>,
    /// Tenant/Organization A context.
    pub ctx_org_a: TenantCtx,
    /// Distinct Tenant/Organization B context (must never read or mutate Org A rows).
    pub ctx_org_b: TenantCtx,
}

/// Additional ports for the optional writable master-data, reporting and print profile.
pub struct ExtendedSuitePorts {
    /// Organization & direction directory port.
    pub orgs: Arc<dyn OrgDirectoryPort>,
    /// Counterparty & contracts directory port.
    pub parties: Arc<dyn PartyDirectoryPort>,
    /// Stock items & warehouses catalog port.
    pub stock: Arc<dyn StockCatalogPort>,
    /// Chart of accounts port.
    pub accounts: Arc<dyn AccountPlanPort>,
    /// Effective-dated currency rates port.
    pub currency_rates: Arc<dyn CurrencyRatePort>,
    /// Analytical report execution port.
    pub reports: Arc<dyn ReportQueryPort>,
    /// Printable form rendering port.
    pub print_forms: Arc<dyn PrintFormPort>,
}

fn err(msg: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code("aifina.compliance.assertion_failed", msg.into()).with_status(500)
}

async fn join_pair<A, B>(a: A, b: B) -> (A::Output, B::Output)
where
    A: std::future::Future,
    B: std::future::Future,
{
    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);
    let mut out_a = None;
    let mut out_b = None;
    std::future::poll_fn(|cx| {
        if out_a.is_none()
            && let std::task::Poll::Ready(v) = a.as_mut().poll(cx)
        {
            out_a = Some(v);
        }
        if out_b.is_none()
            && let std::task::Poll::Ready(v) = b.as_mut().poll(cx)
        {
            out_b = Some(v);
        }
        match (out_a.take(), out_b.take()) {
            (Some(va), Some(vb)) => std::task::Poll::Ready((va, vb)),
            (oa, ob) => {
                out_a = oa;
                out_b = ob;
                std::task::Poll::Pending
            }
        }
    })
    .await
}

fn check(cond: bool, msg: impl Into<String>) -> Result<(), ProblemDetails> {
    if cond { Ok(()) } else { Err(err(msg)) }
}

fn line_id(seq: u64) -> Result<erp_sdk_core::PrefixedUlid, ProblemDetails> {
    erp_sdk_core::PrefixedUlid::from_parts("jln", 1_700_000_000_000, 0, seq)
        .map_err(|e| err(e.to_string()))
}

/// Executes the full cross-backend compliance suite covering hierarchy/owner catalogs,
/// tenant isolation, balanced GL + reversal, accumulation `ForbidNegative` + turnovers +
/// balances_and_turnovers, bitemporal `slice_last`/`slice_first`, calculation registers,
/// settings and document CAS, derivation links, outbox enqueue, and transaction rollback.
pub async fn run_extended_compliance_suite(
    extra: &ExtendedSuitePorts,
    p: &ComplianceSuitePorts,
) -> Result<(), ProblemDetails> {
    let a = &p.ctx_org_a;
    let b = &p.ctx_org_b;
    let d1 = BusinessDate::new(2026, 3, 1).map_err(|e| err(e.to_string()))?;
    let d2 = BusinessDate::new(2026, 3, 15).map_err(|e| err(e.to_string()))?;
    let d3 = BusinessDate::new(2026, 3, 20).map_err(|e| err(e.to_string()))?;

    // 0. Org profile, directions, parties, contracts, stock items, warehouses, CoA & FX rates.
    extra
        .orgs
        .upsert_org(
            a,
            OrgRecord {
                org_id: a.org_id.clone(),
                name: "Alpha Corp".to_owned(),
                base_currency: CurrencyCode::USD,
                parent_org_id: None,
                active: true,
                tax_code: Some("100200300".to_owned()),
                legal_address: Some("1 Main St".to_owned()),
                tax_regime_code: Some("standard_vat".to_owned()),
                accounting_policy: BTreeMap::new(),
                bank_accounts: vec![],
                signers: vec![],
                version: 0,
                is_demo: false,
            },
        )
        .await?;
    check(
        extra
            .orgs
            .get_org(a, &a.org_id)
            .await?
            .is_some_and(|o| o.name == "Alpha Corp"),
        "org upsert/get roundtrip failed",
    )?;
    extra
        .orgs
        .upsert_direction(
            a,
            DirectionRecord {
                direction_id: "dir_hq".to_owned(),
                title: "Headquarters".to_owned(),
                active: true,
            },
        )
        .await?;
    check(
        extra.orgs.list_directions(b).await?.is_empty(),
        "tenant isolation failed on org directions",
    )?;
    let party_id = PartyId::from_parts(1_700_000_000_000, 0, 50);
    extra
        .parties
        .upsert_party(
            a,
            PartyRecord {
                party_id: party_id.clone(),
                kind: PartyKind::Organization,
                name: "Beta Supplier".to_owned(),
                tax_code: Some("999888777".to_owned()),
                default_currency: CurrencyCode::USD,
                active: true,
            },
        )
        .await?;
    check(
        extra.parties.get_party(b, &party_id).await?.is_none(),
        "tenant isolation failed on parties",
    )?;
    let contract_id = aifina_sdk_domain::ids::ContractId::from_parts(1_700_000_000_000, 0, 51);
    extra
        .parties
        .upsert_contract(
            a,
            ContractRecord {
                contract_id,
                party_id: party_id.clone(),
                number: "CNT-01".to_owned(),
                title: "Supply Agreement".to_owned(),
                currency: CurrencyCode::USD,
                valid_from: d1,
                credit_limit: None,
                version: 1,
            },
        )
        .await?;
    check(
        extra.parties.list_contracts(a, &party_id).await?.len() == 1,
        "contract list failed",
    )?;
    let item_id = ItemSkuId::from_parts(1_700_000_000_000, 0, 60);
    extra
        .stock
        .upsert_item(
            a,
            StockItemRecord {
                item_id: item_id.clone(),
                sku: "SKU-LAP".to_owned(),
                title: "Laptop".to_owned(),
                uom: "pcs".to_owned(),
                is_stocked: true,
                default_account_code: "41.01".to_owned(),
            },
        )
        .await?;
    let wh_id = WarehouseId::from_parts(1_700_000_000_000, 0, 61);
    extra
        .stock
        .upsert_warehouse(
            a,
            WarehouseRecord {
                warehouse_id: wh_id,
                code: "WH-MAIN".to_owned(),
                title: "Main Warehouse".to_owned(),
                active: true,
            },
        )
        .await?;
    check(
        extra.stock.get_item(b, &item_id).await?.is_none(),
        "tenant isolation failed on stock items",
    )?;
    extra
        .accounts
        .upsert_account(
            a,
            AccountRecord {
                account_id: AccountId::from_parts(1_700_000_000_000, 0, 70),
                code: "41.01".to_owned(),
                title: "Merchandise".to_owned(),
                kind: AccountKind::Asset,
                dimension_keys: vec![],
                postable: true,
            },
        )
        .await?;
    check(
        extra.accounts.find_by_code(a, "41.01").await?.is_some(),
        "account upsert/find_by_code failed",
    )?;
    extra
        .currency_rates
        .set_rate(
            a,
            CurrencyRateRecord {
                base_currency: CurrencyCode::EUR,
                quote_currency: CurrencyCode::USD,
                effective_date: d1,
                rate: RationalRate::new(110, 100).map_err(|e| err(e.to_string()))?,
            },
        )
        .await?;
    check(
        extra
            .currency_rates
            .get_rate_on(a, CurrencyCode::EUR, CurrencyCode::USD, d2)
            .await?
            .is_some(),
        "currency rate set/get failed",
    )?;

    run_domain_ports_compliance_suite(p).await?;

    // 10. Journal listing, OSV & Account Card reports, Print form 404/200, and archive_draft guard.
    check(
        !p.ledger
            .list_journal_entries(a, d1, d3, None)
            .await?
            .is_empty(),
        "list_journal_entries returned empty for Org A",
    )?;
    let osv = extra
        .reports
        .run_report(
            a,
            ReportQueryRequest {
                report_key: "standard.osv".to_owned(),
                from_date: d1,
                to_date: d3,
                filters: BTreeMap::from([("currency".to_owned(), json!("USD"))]),
            },
        )
        .await?;
    check(
        osv.totals.get("isBalanced") == Some(&ReportCellValue::Bool(true)),
        "standard.osv report must report isBalanced == true",
    )?;
    let missing_print = extra
        .print_forms
        .render_document(
            a,
            PrintRenderRequest {
                template_key: "standard.doc_pdf".to_owned(),
                document_id: DocumentId::from_parts(1_700_000_000_000, 0, 9999),
                format: PrintOutputFormat::PdfA2u,
                params: BTreeMap::new(),
            },
        )
        .await;
    check(
        missing_print.is_err(),
        "print_forms must fail when document does not exist",
    )?;
    let temp_draft = p
        .documents
        .save_draft(
            a,
            DocumentDraft {
                id: None,
                expected_version: None,
                doc_kind: "comp.temp".to_owned(),
                economic_date: d2,
                party_id: None,
                currency: CurrencyCode::USD,
                total: Money::new(1000, CurrencyCode::USD).map_err(|e| err(e.to_string()))?,
                required_capability: None,
                header: json!({}),
                lines: vec![],
            },
        )
        .await?;
    let receipt = extra
        .print_forms
        .render_document(
            a,
            PrintRenderRequest {
                template_key: "standard.doc_pdf".to_owned(),
                document_id: temp_draft.id.clone(),
                format: PrintOutputFormat::PdfA2u,
                params: BTreeMap::new(),
            },
        )
        .await?;
    check(!receipt.sha256_hex.is_empty(), "print sha256_hex empty")?;
    p.documents.archive_draft(a, &temp_draft.id).await?;
    check(
        p.documents.get_document(a, &temp_draft.id).await?.is_none(),
        "archive_draft failed to remove unreferenced draft",
    )?;

    Ok(())
}

/// Runs the transactional suite for hosts where writes to master data, printing and
/// physical draft deletion are optional or reserved for separate product commands.
/// Includes the same journal, register, CAS, tenant isolation and rollback checks.
pub async fn run_domain_ports_compliance_suite(
    p: &ComplianceSuitePorts,
) -> Result<(), ProblemDetails> {
    let a = &p.ctx_org_a;
    let b = &p.ctx_org_b;
    let d1 = BusinessDate::new(2026, 3, 1).map_err(|e| err(e.to_string()))?;
    let d2 = BusinessDate::new(2026, 3, 15).map_err(|e| err(e.to_string()))?;
    let d3 = BusinessDate::new(2026, 3, 20).map_err(|e| err(e.to_string()))?;

    // 1. Custom catalog: hierarchy + owner + tenant isolation.
    let root_id = CatalogEntryId::from_parts(1_700_000_000_000, 0, 101);
    let child_id = CatalogEntryId::from_parts(1_700_000_000_000, 0, 102);
    let var_id = CatalogEntryId::from_parts(1_700_000_000_000, 0, 103);

    p.custom_catalogs
        .upsert_entry(
            a,
            CatalogEntry {
                id: root_id.clone(),
                catalog_key: "comp.items".to_owned(),
                code: "GRP-1".to_owned(),
                title: "Hardware".to_owned(),
                parent_id: None,
                owner_id: None,
                is_folder: true,
                fields: BTreeMap::new(),
                active: true,
            },
        )
        .await?;
    p.custom_catalogs
        .upsert_entry(
            a,
            CatalogEntry {
                id: child_id.clone(),
                catalog_key: "comp.items".to_owned(),
                code: "SKU-1".to_owned(),
                title: "Laptop".to_owned(),
                parent_id: Some(root_id.clone()),
                owner_id: None,
                is_folder: false,
                fields: BTreeMap::new(),
                active: true,
            },
        )
        .await?;
    p.custom_catalogs
        .upsert_entry(
            a,
            CatalogEntry {
                id: var_id.clone(),
                catalog_key: "comp.variants".to_owned(),
                code: "VAR-1".to_owned(),
                title: "16GB Silver".to_owned(),
                parent_id: None,
                owner_id: Some(child_id.clone()),
                is_folder: false,
                fields: BTreeMap::new(),
                active: true,
            },
        )
        .await?;

    check(
        p.custom_catalogs
            .get_entry(b, "comp.items", &child_id)
            .await?
            .is_none(),
        "tenant isolation failed: Org B read Org A catalog entry",
    )?;
    check(
        p.custom_catalogs
            .children_of(a, "comp.items", Some(&root_id))
            .await?
            .len()
            == 1,
        "children_of failed to return direct child",
    )?;
    check(
        p.custom_catalogs
            .ancestors_of(a, "comp.items", &child_id)
            .await?
            .len()
            == 1,
        "ancestors_of failed to return parent folder",
    )?;
    check(
        p.custom_catalogs
            .by_owner(a, "comp.variants", &child_id)
            .await?
            .len()
            == 1,
        "by_owner failed to return subordinate entry",
    )?;
    let _page = p
        .custom_catalogs
        .query_entries(
            a,
            CatalogQuery {
                catalog_key: "comp.items".to_owned(),
                search: Some("lap".to_owned()),
                parent_id: None,
                owner_id: None,
                include_inactive: false,
                page: PageRequest {
                    limit: 10,
                    cursor: None,
                    sort: Vec::new(),
                },
            },
        )
        .await?;

    // 2. Balanced ledger post, unbalanced reject, idempotency, balance, reversal.
    let doc_id = DocumentId::from_parts(1_700_000_000_000, 0, 201);
    let amt = Money::new(50_000, CurrencyCode::USD).map_err(|e| err(e.to_string()))?;
    let unbalanced = p
        .ledger
        .post_journal(
            a,
            JournalPostRequest {
                idempotency_key: "comp-unbal-0000000001".to_owned(),
                source_document_id: doc_id.clone(),
                economic_date: d1,
                legs: vec![LedgerLeg {
                    line_id: line_id(1)?,
                    account_code: "41.01".to_owned(),
                    side: PostingSide::Debit,
                    amount: amt,
                    memo: "bad".to_owned(),
                    dimensions: BTreeMap::new(),
                }],
            },
        )
        .await;
    check(unbalanced.is_err(), "unbalanced journal must be rejected")?;

    let jrn = p
        .ledger
        .post_journal(
            a,
            JournalPostRequest {
                idempotency_key: "comp-bal-00000000001".to_owned(),
                source_document_id: doc_id.clone(),
                economic_date: d1,
                legs: vec![
                    LedgerLeg {
                        line_id: line_id(2)?,
                        account_code: "41.01".to_owned(),
                        side: PostingSide::Debit,
                        amount: amt,
                        memo: "receipt".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                    LedgerLeg {
                        line_id: line_id(3)?,
                        account_code: "60.01".to_owned(),
                        side: PostingSide::Credit,
                        amount: amt,
                        memo: "ap".to_owned(),
                        dimensions: BTreeMap::new(),
                    },
                ],
            },
        )
        .await?;
    check(
        p.ledger
            .get_account_balance(a, "41.01", CurrencyCode::USD, d2)
            .await?
            .minor
            == 50_000,
        "Org A 41.01 balance mismatch",
    )?;
    check(
        p.ledger
            .get_account_balance(b, "41.01", CurrencyCode::USD, d2)
            .await?
            .minor
            == 0,
        "tenant isolation failed: Org B sees Org A ledger balance",
    )?;
    let _rev = p
        .ledger
        .reverse_journal(a, &jrn.journal_entry_id, d3, "comp-rev-00000000001")
        .await?;
    check(
        p.ledger
            .get_account_balance(a, "41.01", CurrencyCode::USD, d3)
            .await?
            .minor
            == 0,
        "reversal failed to net 41.01 balance back to zero",
    )?;

    // 3. Accumulation register: ForbidNegative + balances + turnovers + balances_and_turnovers.
    let mut dims = BTreeMap::new();
    dims.insert("item".to_owned(), "SKU-1".to_owned());
    let mut q_in = BTreeMap::new();
    q_in.insert("qty".to_owned(), QtyMicro(10_000_000));
    p.accumulation_registers
        .record_deltas(
            a,
            &doc_id,
            d1,
            vec![AccumulationDelta {
                register_key: "comp.stock".to_owned(),
                sign: RegisterSign::Receipt,
                dimensions: dims.clone(),
                money_deltas: BTreeMap::new(),
                qty_deltas: q_in,
            }],
        )
        .await?;
    let mut q_too_much = BTreeMap::new();
    q_too_much.insert("qty".to_owned(), QtyMicro(15_000_000));
    check(
        p.accumulation_registers
            .record_deltas(
                a,
                &doc_id,
                d2,
                vec![AccumulationDelta {
                    register_key: "comp.stock".to_owned(),
                    sign: RegisterSign::Expense,
                    dimensions: dims.clone(),
                    money_deltas: BTreeMap::new(),
                    qty_deltas: q_too_much,
                }],
            )
            .await
            .is_err(),
        "ForbidNegative guard must reject negative balance",
    )?;
    let bal = p
        .accumulation_registers
        .query_balances(
            a,
            AccumulationBalanceQuery {
                register_key: "comp.stock".to_owned(),
                as_of: d2,
                dimension_filter: dims.clone(),
            },
        )
        .await?;
    check(
        bal.len() == 1 && bal[0].qty_balances.get("qty").map(|q| q.raw()) == Some(10_000_000),
        "accumulation balance mismatch",
    )?;
    let bt = p
        .accumulation_registers
        .query_balances_and_turnovers(
            a,
            AccumulationTurnoverQuery {
                register_key: "comp.stock".to_owned(),
                from_date: d2,
                to_date: d3,
                dimension_filter: dims.clone(),
            },
        )
        .await?;
    check(
        bt.len() == 1 && bt[0].opening_qty.get("qty").map(|q| q.raw()) == Some(10_000_000),
        "balances_and_turnovers opening mismatch",
    )?;

    // 4. Info register: bitemporal slice_last & slice_first.
    let mut pdims = BTreeMap::new();
    pdims.insert("item".to_owned(), "SKU-1".to_owned());
    let mut v1 = BTreeMap::new();
    v1.insert("price".to_owned(), json!(100));
    p.info_registers
        .write_record(
            a,
            InfoRegisterWrite {
                register_key: "comp.prices".to_owned(),
                valid_from: d1,
                dimensions: pdims.clone(),
                values: v1,
            },
        )
        .await?;
    let mut v2 = BTreeMap::new();
    v2.insert("price".to_owned(), json!(120));
    p.info_registers
        .write_record(
            a,
            InfoRegisterWrite {
                register_key: "comp.prices".to_owned(),
                valid_from: d2,
                dimensions: pdims.clone(),
                values: v2,
            },
        )
        .await?;
    let sl = p
        .info_registers
        .slice_last(
            a,
            InfoRegisterQuery {
                register_key: "comp.prices".to_owned(),
                as_of: d2,
                dimension_filter: pdims.clone(),
            },
        )
        .await?;
    check(
        sl.len() == 1 && sl[0].values.get("price") == Some(&json!(120)),
        "slice_last did not return latest effective price",
    )?;
    let sf = p
        .info_registers
        .slice_first(
            a,
            InfoRegisterQuery {
                register_key: "comp.prices".to_owned(),
                as_of: d1,
                dimension_filter: pdims.clone(),
            },
        )
        .await?;
    check(
        sf.len() == 1 && sf[0].values.get("price") == Some(&json!(100)),
        "slice_first did not return earliest effective price",
    )?;

    // 5. Calculation register + reversal.
    let bonus = Money::new(50_00, CurrencyCode::USD).map_err(|e| err(e.to_string()))?;
    p.calculation_registers
        .write_calculation(
            a,
            CalculationRegisterRecord {
                record_id: "calc_1".to_owned(),
                register_key: "comp.bonus".to_owned(),
                source_document_id: doc_id.clone(),
                calc_kind: "sales_bonus".to_owned(),
                action_period_start: d1,
                action_period_end: d3,
                base_period_start: None,
                base_period_end: None,
                is_reversal: false,
                dimensions: dims.clone(),
                amount: bonus,
            },
        )
        .await?;
    let revs = p
        .calculation_registers
        .reverse_calculations(a, "comp.bonus", &doc_id)
        .await?;
    check(
        revs.len() == 1 && revs[0].amount.minor == -50_00,
        "calculation register reversal failed",
    )?;

    // 6. Settings store CAS + tenant isolation.
    let s1 = p
        .settings
        .set_setting(a, "comp.mode", json!("fifo"), Some(0), 1000)
        .await?;
    check(s1.version == 1, "settings version must start at 1")?;
    check(
        p.settings
            .set_setting(a, "comp.mode", json!("lifo"), Some(0), 1001)
            .await
            .is_err(),
        "stale settings CAS must return 409",
    )?;
    check(
        p.settings.get_setting(b, "comp.mode").await?.is_none(),
        "tenant isolation failed on settings store",
    )?;

    // 7. Derivation links.
    let child_doc_id = DocumentId::from_parts(1_700_000_000_000, 0, 202);
    p.derivations
        .record_derivation(
            a,
            DocumentDerivationLink {
                parent_doc_id: doc_id.clone(),
                child_doc_id: child_doc_id.clone(),
                relation: "derived_from".to_owned(),
                target_ref: None,
            },
        )
        .await?;
    check(
        p.derivations.list_children(a, &doc_id).await?.len() == 1,
        "derivation list_children failed",
    )?;

    // 8. Outbox publisher.
    let event = |seq| {
        EventEnvelope::new_from_typed(
            EventMetadata {
                event_id: EventId::from_parts(1_700_000_000_000, 0, seq),
                event_type: "comp.test".to_owned(),
                schema_version: 1,
                kind: EventKind::Integration,
                tenant_id: a.tenant_id.clone(),
                org_id: a.org_id.clone(),
                actor_id: a.actor_id.clone(),
                actor_kind: a.actor_kind,
                correlation_id: a.correlation_id.clone(),
                causation_id: None,
                idempotency_key: Some(format!("comp-obx-{seq:010}")),
                occurred_at_utc_ms: 1_700_000_000_000,
                producer: "compliance".to_owned(),
                partition_key: None,
                policy_epoch: a.policy_epoch,
                headers: BTreeMap::new(),
            },
            &json!({"ok": true}),
        )
    };
    let before = (p.outbox_count)(a).await?;
    check(
        !p.outbox.enqueue_outbox(a, event(301)?).await?.is_empty(),
        "outbox id empty",
    )?;
    check(
        (p.outbox_count)(a).await?.checked_sub(before) == Some(1),
        "outbox probe did not observe the committed event",
    )?;

    // 9. Document compare-and-swap and immutability.
    let draft = |seq| DocumentDraft {
        id: Some(DocumentId::from_parts(1_700_000_000_000, 0, seq)),
        expected_version: None,
        doc_kind: "comp.test_doc".to_owned(),
        economic_date: d2,
        party_id: None,
        currency: CurrencyCode::USD,
        total: amt,
        required_capability: None,
        header: json!({"note": "initial"}),
        lines: vec![],
    };
    check_document_cas(p, draft(290)).await?;

    // 10A. Create and validate inside the doomed transaction.
    check_rollback(p, draft(298), None, event(302)?, &dims, 9).await?;

    // 10B. Post an already committed Validated v2 inside the doomed transaction.
    let existing = draft(299);
    let saved = p.documents.save_draft(a, existing.clone()).await?;
    let validated = p
        .documents
        .transition_status(
            a,
            transition(
                &saved.id,
                DocumentStatus::Draft,
                1,
                DocumentStatus::Validated,
            ),
        )
        .await?;
    check(
        validated.status == DocumentStatus::Validated && validated.version == 2,
        "rollback fixture requires a committed Validated v2",
    )?;
    check_rollback(p, existing, Some(validated), event(303)?, &dims, 11).await
}

fn transition(
    id: &DocumentId,
    expected_status: DocumentStatus,
    expected_version: u32,
    next_status: DocumentStatus,
) -> DocumentStatusTransition {
    DocumentStatusTransition::new(id.clone(), expected_status, expected_version, next_status)
}

fn check_error<T>(
    result: Result<T, ProblemDetails>,
    status: u16,
    code: Option<&str>,
    case: &str,
) -> Result<(), ProblemDetails> {
    match result {
        Err(e) if e.status == status && code.is_none_or(|c| e.code == c) => Ok(()),
        Err(e) => Err(err(format!(
            "{case}: expected {status} {code:?}, got {} {} ({})",
            e.status, e.code, e.detail
        ))),
        Ok(_) => Err(err(format!(
            "{case}: expected {status}, operation succeeded"
        ))),
    }
}

async fn check_unchanged(
    p: &ComplianceSuitePorts,
    doc: &DocumentRecord,
    case: &str,
) -> Result<(), ProblemDetails> {
    check(
        p.documents
            .get_document(&p.ctx_org_a, &doc.id)
            .await?
            .as_ref()
            == Some(doc),
        format!("{case}: stored document changed"),
    )
}

async fn check_document_cas(
    p: &ComplianceSuitePorts,
    draft: DocumentDraft,
) -> Result<(), ProblemDetails> {
    use DocumentStatus::{Draft, Posted, Validated};
    let a = &p.ctx_org_a;
    let b = &p.ctx_org_b;
    let docs = &p.documents;
    let conflict = Some("aifina.concurrency.version_conflict");
    let original = docs.save_draft(a, draft.clone()).await?;
    let id = &original.id;
    check(
        Some(id) == draft.id.as_ref() && original.status == Draft && original.version == 1,
        "explicit create must preserve id and return Draft v1",
    )?;

    for (case, tr, status, code) in [
        (
            "wrong document kind",
            transition(id, Draft, 1, Validated).with_expected_doc_kind("comp.other_doc"),
            404,
            Some("aifina.document.not_found"),
        ),
        (
            "illegal transition",
            transition(id, Draft, 1, Posted),
            409,
            Some("axioma.workflow.illegal_transition"),
        ),
        (
            "stale transition",
            transition(id, Draft, 2, Validated),
            409,
            conflict,
        ),
        (
            "wrong expected status",
            transition(id, Validated, 1, Posted),
            409,
            conflict,
        ),
        (
            "zero version before matrix check",
            transition(id, Draft, 0, Posted),
            422,
            Some("aifina.validation.invalid_version"),
        ),
    ] {
        check_error(docs.transition_status(a, tr).await, status, code, case)?;
        check_unchanged(p, &original, case).await?;
    }

    let wrong_kind = PostingTransaction {
        transition_status: Some(
            transition(id, Draft, 2, Validated).with_expected_doc_kind("comp.other_doc"),
        ),
        ..PostingTransaction::default()
    };
    check_error(
        p.tx_manager.commit_atomic(a, wrong_kind).await,
        404,
        Some("aifina.document.not_found"),
        "kind mismatch must hide version conflicts",
    )?;
    check_unchanged(p, &original, "transaction kind mismatch").await?;

    let update = DocumentDraft {
        expected_version: Some(1),
        header: json!({"note": "edited"}),
        ..draft.clone()
    };
    for (case, request, status, code) in [
        (
            "duplicate create",
            DocumentDraft {
                expected_version: None,
                ..update.clone()
            },
            409,
            conflict,
        ),
        (
            "stale draft",
            DocumentDraft {
                expected_version: Some(2),
                ..update.clone()
            },
            409,
            conflict,
        ),
        (
            "different document kind",
            DocumentDraft {
                doc_kind: "comp.other_doc".to_owned(),
                ..update.clone()
            },
            409,
            None,
        ),
        (
            "update without id",
            DocumentDraft {
                id: None,
                ..update.clone()
            },
            422,
            None,
        ),
        (
            "zero draft version",
            DocumentDraft {
                expected_version: Some(0),
                ..update.clone()
            },
            422,
            None,
        ),
    ] {
        check_error(docs.save_draft(a, request).await, status, code, case)?;
        check_unchanged(p, &original, case).await?;
    }

    let missing = DocumentId::from_parts(1_700_000_000_000, 0, 291);
    for (case, ctx, target) in [
        ("missing document", a, &missing),
        ("cross-org access", b, id),
    ] {
        check_error(
            docs.transition_status(ctx, transition(target, Draft, 1, Validated))
                .await,
            404,
            None,
            case,
        )?;
        check_error(
            docs.save_draft(
                ctx,
                DocumentDraft {
                    id: Some(target.clone()),
                    ..update.clone()
                },
            )
            .await,
            404,
            None,
            case,
        )?;
        check(
            docs.get_document(ctx, target).await?.is_none(),
            format!("{case}: document leaked or was created"),
        )?;
        check_unchanged(p, &original, case).await?;
    }

    let mismatched = PostingTransaction {
        upsert_document: Some(update.clone()),
        transition_status: Some(transition(&missing, Draft, 2, Validated)),
        ..PostingTransaction::default()
    };
    check_error(
        p.tx_manager.commit_atomic(a, mismatched).await,
        422,
        Some("aifina.validation.invalid_payload"),
        "mismatched transaction ids",
    )?;
    check_unchanged(p, &original, "mismatched transaction ids").await?;

    let validated = docs
        .transition_status(a, transition(id, Draft, 1, Validated))
        .await?;
    check(
        validated.status == Validated && validated.version == 2,
        "expected Validated v2",
    )?;
    let post = transition(id, Validated, 2, Posted);
    let pair = join_pair(
        docs.transition_status(a, post.clone()),
        docs.transition_status(a, post),
    )
    .await;
    let posted = match pair {
        (Ok(winner), Err(loser)) | (Err(loser), Ok(winner))
            if loser.status == 409 && loser.code == "aifina.concurrency.version_conflict" =>
        {
            winner
        }
        _ => {
            return Err(err(
                "concurrent posting must yield exactly one success and one 409 version conflict",
            ));
        }
    };
    check(
        posted.id == *id && posted.status == Posted && posted.version == 3,
        "concurrent winner must return Posted v3",
    )?;
    check_unchanged(p, &posted, "concurrent posting").await?;
    check_error(
        docs.save_draft(
            a,
            DocumentDraft {
                expected_version: Some(3),
                ..update
            },
        )
        .await,
        409,
        None,
        "editing Posted document",
    )?;
    check_unchanged(p, &posted, "editing Posted document").await?;

    // A real update advances the draft version. A combined transition must compare
    // against the new version, and failure must also undo the preceding edit.
    let edit_id = DocumentId::from_parts(1_700_000_000_000, 0, 292);
    let mut edit = DocumentDraft {
        id: Some(edit_id.clone()),
        ..draft
    };
    let created = docs.save_draft(a, edit.clone()).await?;
    edit.expected_version = Some(1);
    edit.header = json!({"note": "revision two"});
    let edited = docs.save_draft(a, edit.clone()).await?;
    check(
        edited.status == Draft
            && edited.version == 2
            && edited.header == edit.header
            && edited.number == created.number,
        "draft update must preserve number and produce Draft v2",
    )?;
    check_error(
        docs.save_draft(a, edit.clone()).await,
        409,
        conflict,
        "replaying stale draft update",
    )?;
    check_unchanged(p, &edited, "replaying stale draft update").await?;
    edit.expected_version = Some(2);
    edit.header = json!({"note": "revision three"});
    let combined = |version| PostingTransaction {
        upsert_document: Some(edit.clone()),
        transition_status: Some(transition(&edit_id, Draft, version, Validated)),
        ..PostingTransaction::default()
    };
    check_error(
        p.tx_manager.commit_atomic(a, combined(2)).await,
        409,
        conflict,
        "pre-save version",
    )?;
    check_unchanged(p, &edited, "pre-save version").await?;
    let receipt = p.tx_manager.commit_atomic(a, combined(3)).await?;
    let committed = receipt
        .document
        .ok_or_else(|| err("combined transaction missing document"))?;
    check(
        committed.id == edit_id
            && committed.status == Validated
            && committed.version == 4
            && committed.header == edit.header,
        "combined edit and validation must return Validated v4",
    )?;
    check_unchanged(p, &committed, "combined edit and validation").await
}

async fn check_rollback(
    p: &ComplianceSuitePorts,
    draft: DocumentDraft,
    existing: Option<DocumentRecord>,
    event: EventEnvelope,
    dims: &BTreeMap<String, String>,
    line_seq: u64,
) -> Result<(), ProblemDetails> {
    use DocumentStatus::{Draft, Posted, Validated};
    let a = &p.ctx_org_a;
    let id = draft
        .id
        .clone()
        .ok_or_else(|| err("rollback fixture requires an explicit id"))?;
    let date = draft.economic_date;
    let amount = draft.total;
    let (case, upsert_document, tr) = if existing.is_some() {
        (
            "rollback posting",
            None,
            transition(&id, Validated, 2, Posted),
        )
    } else {
        (
            "rollback creation",
            Some(draft),
            transition(&id, Draft, 1, Validated),
        )
    };
    check(
        p.documents.get_document(a, &id).await? == existing,
        format!("{case}: unexpected starting state"),
    )?;
    let gl_before = p.ledger.get_trial_balance(a, date, date).await?;
    let outbox_before = (p.outbox_count)(a).await?;
    let tx = PostingTransaction {
        upsert_document,
        transition_status: Some(tr),
        journal_posting: Some((
            format!("comp-rollback-{line_seq:07}"),
            id.clone(),
            date,
            vec![
                LedgerLeg {
                    line_id: line_id(line_seq)?,
                    account_code: "99.01".to_owned(),
                    side: PostingSide::Debit,
                    amount,
                    memo: "rollback".to_owned(),
                    dimensions: BTreeMap::new(),
                },
                LedgerLeg {
                    line_id: line_id(line_seq + 1)?,
                    account_code: "99.02".to_owned(),
                    side: PostingSide::Credit,
                    amount,
                    memo: "rollback".to_owned(),
                    dimensions: BTreeMap::new(),
                },
            ],
        )),
        accumulation_deltas: vec![(
            id.clone(),
            date,
            vec![AccumulationDelta {
                register_key: "comp.stock".to_owned(),
                sign: RegisterSign::Expense,
                dimensions: dims.clone(),
                money_deltas: BTreeMap::new(),
                qty_deltas: BTreeMap::from([("qty".to_owned(), QtyMicro(999_000_000))]),
            }],
        )],
        outbox_events: vec![event],
        ..PostingTransaction::default()
    };
    check_error(
        p.tx_manager.commit_atomic(a, tx).await,
        409,
        Some("aifina.register.negative_balance"),
        case,
    )?;
    check(
        p.documents.get_document(a, &id).await? == existing,
        format!("{case}: document changed"),
    )?;
    check(
        p.ledger.get_trial_balance(a, date, date).await? == gl_before,
        format!("{case}: GL changed"),
    )?;
    check(
        (p.outbox_count)(a).await? == outbox_before,
        format!("{case}: outbox count changed"),
    )?;
    check(
        p.derivations
            .find_journal_for_document(a, &id)
            .await?
            .is_none(),
        format!("{case}: journal link survived"),
    )
}
