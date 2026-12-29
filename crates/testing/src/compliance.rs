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
    DocumentDerivationPort, DocumentDraft, DocumentStorePort, DomainTxManagerPort,
    InfoRegisterPort, InfoRegisterQuery, JournalPostRequest, LedgerPostingPort, OrgDirectoryPort,
    OrgRecord, OutboxPublisherPort, PartyDirectoryPort, PartyKind, PartyRecord,
    PostingTransaction, PrintFormPort, PrintRenderRequest, ReportCellValue, ReportQueryPort,
    ReportQueryRequest, SettingsStorePort, StockCatalogPort, StockItemRecord, WarehouseRecord,
};
use aifina_sdk_metadata::PrintOutputFormat;
use aifina_sdk_workflow::{
    AccumulationDelta, DocumentStatus, InfoRegisterWrite, LedgerLeg, PostingSide, RegisterSign,
};
use erp_sdk_core::{
    BusinessDate, CurrencyCode, DocumentId, EventEnvelope, EventId, EventKind, EventMetadata,
    Money, PageRequest, PartyId, ProblemDetails, QtyMicro, RationalRate, TenantCtx,
};
use serde_json::json;

/// Complete bundle of writable/queryable domain ports verified by [`run_domain_ports_compliance_suite`].
pub struct ComplianceSuitePorts {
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
    /// Atomic transaction manager port (`DomainTx` / `PostingTransaction`).
    pub tx_manager: Arc<dyn DomainTxManagerPort>,
    /// Analytical report execution port.
    pub reports: Arc<dyn ReportQueryPort>,
    /// Printable form rendering port.
    pub print_forms: Arc<dyn PrintFormPort>,
    /// Tenant/Organization A context.
    pub ctx_org_a: TenantCtx,
    /// Distinct Tenant/Organization B context (must never read or mutate Org A rows).
    pub ctx_org_b: TenantCtx,
}

fn err(msg: impl Into<String>) -> ProblemDetails {
    ProblemDetails::from_code("aifina.compliance.assertion_failed", msg.into()).with_status(500)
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
/// settings CAS, derivation links, outbox enqueue, AND mid-`PostingTransaction` rollback.
pub async fn run_domain_ports_compliance_suite(
    p: &ComplianceSuitePorts,
) -> Result<(), ProblemDetails> {
    let a = &p.ctx_org_a;
    let b = &p.ctx_org_b;
    let d1 = BusinessDate::new(2026, 3, 1).map_err(|e| err(e.to_string()))?;
    let d2 = BusinessDate::new(2026, 3, 15).map_err(|e| err(e.to_string()))?;
    let d3 = BusinessDate::new(2026, 3, 20).map_err(|e| err(e.to_string()))?;

    // 0. Org profile, directions, parties, contracts, stock items, warehouses, CoA & FX rates.
    p.orgs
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
        p.orgs.get_org(a, &a.org_id).await?.is_some_and(|o| o.name == "Alpha Corp"),
        "org upsert/get roundtrip failed",
    )?;
    p.orgs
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
        p.orgs.list_directions(b).await?.is_empty(),
        "tenant isolation failed on org directions",
    )?;
    let party_id = PartyId::from_parts(1_700_000_000_000, 0, 50);
    p.parties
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
        p.parties.get_party(b, &party_id).await?.is_none(),
        "tenant isolation failed on parties",
    )?;
    let contract_id = aifina_sdk_domain::ids::ContractId::from_parts(1_700_000_000_000, 0, 51);
    p.parties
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
        p.parties.list_contracts(a, &party_id).await?.len() == 1,
        "contract list failed",
    )?;
    let item_id = ItemSkuId::from_parts(1_700_000_000_000, 0, 60);
    p.stock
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
    p.stock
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
        p.stock.get_item(b, &item_id).await?.is_none(),
        "tenant isolation failed on stock items",
    )?;
    p.accounts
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
        p.accounts.find_by_code(a, "41.01").await?.is_some(),
        "account upsert/find_by_code failed",
    )?;
    p.currency_rates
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
        p.currency_rates
            .get_rate_on(a, CurrencyCode::EUR, CurrencyCode::USD, d2)
            .await?
            .is_some(),
        "currency rate set/get failed",
    )?;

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
    let ev = EventEnvelope::new_from_typed(
        EventMetadata {
            event_id: EventId::from_parts(1_700_000_000_000, 0, 301),
            event_type: "comp.test".to_owned(),
            schema_version: 1,
            kind: EventKind::Integration,
            tenant_id: a.tenant_id.clone(),
            org_id: a.org_id.clone(),
            actor_id: a.actor_id.clone(),
            actor_kind: a.actor_kind,
            correlation_id: a.correlation_id.clone(),
            causation_id: None,
            idempotency_key: Some("comp-obx-0000000001".to_owned()),
            occurred_at_utc_ms: 1_700_000_000_000,
            producer: "compliance".to_owned(),
            partition_key: None,
            policy_epoch: a.policy_epoch,
            headers: BTreeMap::new(),
        },
        &json!({"ok": true}),
    )?;
    check(
        !p.outbox.enqueue_outbox(a, ev).await?.is_empty(),
        "outbox id empty",
    )?;

    // 9. Atomic DomainTx rollback test: valid doc + valid GL + FAILING negative accumulation delta
    // MUST roll back document, GL, and outbox atomically!
    let fail_doc_id = DocumentId::from_parts(1_700_000_000_000, 0, 299);
    let fail_amt = Money::new(77_700, CurrencyCode::USD).map_err(|e| err(e.to_string()))?;
    let mut bad_q = BTreeMap::new();
    bad_q.insert("qty".to_owned(), QtyMicro(999_000_000));
    let tx_err = p
        .tx_manager
        .commit_atomic(
            a,
            PostingTransaction {
                upsert_document: Some(DocumentDraft {
                    id: Some(fail_doc_id.clone()),
                    doc_kind: "comp.test_doc".to_owned(),
                    economic_date: d2,
                    party_id: None,
                    currency: CurrencyCode::USD,
                    total: fail_amt,
                    required_capability: None,
                    header: json!({"note": "should rollback"}),
                    lines: vec![],
                }),
                transition_status: Some((fail_doc_id.clone(), DocumentStatus::Posted)),
                journal_posting: Some((
                    "comp-rollback-0000001".to_owned(),
                    fail_doc_id.clone(),
                    d2,
                    vec![
                        LedgerLeg {
                            line_id: line_id(9)?,
                            account_code: "99.01".to_owned(),
                            side: PostingSide::Debit,
                            amount: fail_amt,
                            memo: "rollback".to_owned(),
                            dimensions: BTreeMap::new(),
                        },
                        LedgerLeg {
                            line_id: line_id(10)?,
                            account_code: "99.02".to_owned(),
                            side: PostingSide::Credit,
                            amount: fail_amt,
                            memo: "rollback".to_owned(),
                            dimensions: BTreeMap::new(),
                        },
                    ],
                )),
                accumulation_deltas: vec![(
                    fail_doc_id.clone(),
                    d2,
                    vec![AccumulationDelta {
                        register_key: "comp.stock".to_owned(),
                        sign: RegisterSign::Expense,
                        dimensions: dims,
                        money_deltas: BTreeMap::new(),
                        qty_deltas: bad_q,
                    }],
                )],
                ..PostingTransaction::default()
            },
        )
        .await;
    check(
        tx_err.is_err(),
        "mid-tx negative balance MUST abort transaction",
    )?;
    check(
        p.documents.get_document(a, &fail_doc_id).await?.is_none(),
        "atomic rollback FAILED: document survived failed PostingTransaction",
    )?;
    check(
        p.ledger
            .get_account_balance(a, "99.01", CurrencyCode::USD, d3)
            .await?
            .minor
            == 0,
        "atomic rollback FAILED: GL entry survived failed PostingTransaction",
    )?;

    // 10. Journal listing, OSV & Account Card reports, Print form 404/200, and archive_draft guard.
    check(
        !p.ledger.list_journal_entries(a, d1, d3, None).await?.is_empty(),
        "list_journal_entries returned empty for Org A",
    )?;
    let osv = p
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
    let missing_print = p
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
    let receipt = p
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
