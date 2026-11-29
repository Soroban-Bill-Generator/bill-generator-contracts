#![cfg(test)]

use super::*;
use soroban_sdk::{
    testutils::{Address as _, Ledger},
    token, Address, BytesN, Env,
};

/// Platform fee used by the test fixture (2.5%).
const FEE_BPS: u32 = 250;
const AMOUNT: i128 = 25_000_000;
const FEE: i128 = AMOUNT * FEE_BPS as i128 / BPS_DENOMINATOR;
const NET: i128 = AMOUNT - FEE;

struct Ctx {
    env: Env,
    contract_id: Address,
    admin: Address,
    treasury: Address,
    issuer: Address,
    payer: Address,
    token: Address,
}

fn setup() -> Ctx {
    let env = Env::default();
    env.mock_all_auths();

    let admin = Address::generate(&env);
    let treasury = Address::generate(&env);
    let issuer = Address::generate(&env);
    let payer = Address::generate(&env);

    let token_admin = Address::generate(&env);
    let token_contract = env.register_stellar_asset_contract_v2(token_admin);
    let token = token_contract.address();

    let contract_id = env.register(InvoiceRegistry, (admin.clone(), treasury.clone(), FEE_BPS));

    Ctx {
        env,
        contract_id,
        admin,
        treasury,
        issuer,
        payer,
        token,
    }
}

fn client<'a>(ctx: &'a Ctx) -> InvoiceRegistryClient<'a> {
    InvoiceRegistryClient::new(&ctx.env, &ctx.contract_id)
}

fn token_client<'a>(ctx: &'a Ctx) -> token::Client<'a> {
    token::Client::new(&ctx.env, &ctx.token)
}

fn token_admin<'a>(ctx: &'a Ctx) -> token::StellarAssetClient<'a> {
    token::StellarAssetClient::new(&ctx.env, &ctx.token)
}

fn sample_invoice_id(env: &Env, val: u8) -> BytesN<32> {
    let mut bytes = [0u8; 32];
    bytes[0] = val;
    BytesN::from_array(env, &bytes)
}

fn sample_hash(env: &Env, val: u8) -> BytesN<32> {
    let mut bytes = [0xff; 32];
    bytes[0] = val;
    BytesN::from_array(env, &bytes)
}

fn register(ctx: &Ctx, id: &BytesN<32>, amount: i128, due_at: u64) -> BytesN<32> {
    let content_hash = sample_hash(&ctx.env, 0xaa);
    client(ctx).register_invoice(&ctx.issuer, id, &amount, &ctx.token, &content_hash, &due_at);
    content_hash
}

#[test]
fn test_constructor_sets_config() {
    let ctx = setup();
    let c = client(&ctx);

    assert_eq!(c.get_admin(), ctx.admin);

    let config = c.get_config();
    assert_eq!(config.admin, ctx.admin);
    assert_eq!(config.treasury, ctx.treasury);
    assert_eq!(config.fee_bps, FEE_BPS);
    assert!(!config.paused);
    assert_eq!(config.version, 1);

    assert_eq!(c.get_stats(), Stats::default());
}

#[test]
#[should_panic]
fn test_constructor_rejects_invalid_fee() {
    let env = Env::default();
    env.mock_all_auths();
    let admin = Address::generate(&env);
    let treasury = Address::generate(&env);
    env.register(InvoiceRegistry, (admin, treasury, MAX_FEE_BPS + 1));
}

#[test]
fn test_register_invoice_success() {
    let ctx = setup();
    ctx.env.ledger().set_timestamp(1_000_000);

    let invoice_id = sample_invoice_id(&ctx.env, 1);
    let content_hash = register(&ctx, &invoice_id, AMOUNT, 2_000_000);

    let record = client(&ctx)
        .get_invoice(&invoice_id)
        .expect("invoice should exist");
    assert_eq!(record.issuer, ctx.issuer);
    assert_eq!(record.payer, None);
    assert_eq!(record.amount, AMOUNT);
    assert_eq!(record.fee, FEE);
    assert_eq!(record.token, ctx.token);
    assert_eq!(record.content_hash, content_hash);
    assert_eq!(record.status, InvoiceStatus::Unpaid);
    assert_eq!(record.created_at, 1_000_000);
    assert_eq!(record.due_at, 2_000_000);
    assert_eq!(record.settled_at, 0);
    assert_eq!(record.paid_amount, 0);
    assert_eq!(record.payment_ref, BytesN::from_array(&ctx.env, &[0u8; 32]));

    let stats = client(&ctx).get_stats();
    assert_eq!(stats.total_invoices, 1);
    assert_eq!(stats.total_settled, 0);
    assert_eq!(stats.total_volume, 0);

    assert_eq!(client(&ctx).get_issuer_invoice_count(&ctx.issuer), 1);
}

#[test]
fn test_register_duplicate_invoice_fails() {
    let ctx = setup();
    let invoice_id = sample_invoice_id(&ctx.env, 2);

    register(&ctx, &invoice_id, AMOUNT, 0);

    let res = client(&ctx).try_register_invoice(
        &ctx.issuer,
        &invoice_id,
        &AMOUNT,
        &ctx.token,
        &sample_hash(&ctx.env, 2),
        &0,
    );
    assert_eq!(res, Err(Ok(ContractError::InvoiceAlreadyExists)));
}

#[test]
fn test_register_invalid_amount_fails() {
    let ctx = setup();
    let invoice_id = sample_invoice_id(&ctx.env, 3);
    let hash = sample_hash(&ctx.env, 3);

    for amount in [0i128, -100i128] {
        let res = client(&ctx).try_register_invoice(
            &ctx.issuer,
            &invoice_id,
            &amount,
            &ctx.token,
            &hash,
            &0,
        );
        assert_eq!(res, Err(Ok(ContractError::InvalidAmount)));
    }
}

#[test]
fn test_register_invalid_due_date_fails() {
    let ctx = setup();
    ctx.env.ledger().set_timestamp(1_000);
    let invoice_id = sample_invoice_id(&ctx.env, 4);
    let hash = sample_hash(&ctx.env, 4);

    for due_at in [1_000u64, 999u64] {
        let res = client(&ctx).try_register_invoice(
            &ctx.issuer,
            &invoice_id,
            &AMOUNT,
            &ctx.token,
            &hash,
            &due_at,
        );
        assert_eq!(res, Err(Ok(ContractError::InvalidDueDate)));
    }

    // Zero means "no expiry" and is always accepted.
    let res =
        client(&ctx).try_register_invoice(&ctx.issuer, &invoice_id, &AMOUNT, &ctx.token, &hash, &0);
    assert!(res.is_ok());
}

#[test]
fn test_pay_invoice_transfers_net_and_fee() {
    let ctx = setup();
    ctx.env.ledger().set_timestamp(1_000_000);
    let invoice_id = sample_invoice_id(&ctx.env, 5);

    token_admin(&ctx).mint(&ctx.payer, &100_000_000);
    register(&ctx, &invoice_id, AMOUNT, 0);

    ctx.env.ledger().set_timestamp(1_500_000);
    client(&ctx).pay_invoice(&ctx.payer, &invoice_id);

    let tokens = token_client(&ctx);
    assert_eq!(tokens.balance(&ctx.payer), 75_000_000);
    assert_eq!(tokens.balance(&ctx.issuer), NET);
    assert_eq!(tokens.balance(&ctx.treasury), FEE);

    let record = client(&ctx).get_invoice(&invoice_id).unwrap();
    assert_eq!(record.status, InvoiceStatus::Paid);
    assert_eq!(record.payer, Some(ctx.payer.clone()));
    assert_eq!(record.paid_amount, AMOUNT);
    assert_eq!(record.settled_at, 1_500_000);
    assert_ne!(record.payment_ref, BytesN::from_array(&ctx.env, &[0u8; 32]));

    let stats = client(&ctx).get_stats();
    assert_eq!(stats.total_settled, 1);
    assert_eq!(stats.total_volume, AMOUNT);
    assert_eq!(stats.total_fees, FEE);

    // Terminal state: neither repay nor cancel is allowed.
    assert_eq!(
        client(&ctx).try_pay_invoice(&ctx.payer, &invoice_id),
        Err(Ok(ContractError::AlreadyPaid))
    );
    assert_eq!(
        client(&ctx).try_cancel_invoice(&ctx.issuer, &invoice_id),
        Err(Ok(ContractError::AlreadyPaid))
    );
}

#[test]
fn test_pay_invoice_after_due_date_fails() {
    let ctx = setup();
    ctx.env.ledger().set_timestamp(1_000);
    let invoice_id = sample_invoice_id(&ctx.env, 6);

    token_admin(&ctx).mint(&ctx.payer, &100_000_000);
    register(&ctx, &invoice_id, AMOUNT, 5_000);

    ctx.env.ledger().set_timestamp(5_001);
    let res = client(&ctx).try_pay_invoice(&ctx.payer, &invoice_id);
    assert_eq!(res, Err(Ok(ContractError::InvoiceExpired)));

    let record = client(&ctx).get_invoice(&invoice_id).unwrap();
    assert_eq!(record.status, InvoiceStatus::Unpaid);
}

#[test]
fn test_fee_change_only_applies_to_new_invoices() {
    let ctx = setup();
    ctx.env.ledger().set_timestamp(1_000_000);
    token_admin(&ctx).mint(&ctx.payer, &100_000_000);

    let invoice_id = sample_invoice_id(&ctx.env, 7);
    let no_fee_invoice = sample_invoice_id(&ctx.env, 8);
    register(&ctx, &invoice_id, AMOUNT, 0);

    client(&ctx).set_fee_bps(&ctx.admin, &0);
    assert_eq!(client(&ctx).get_config().fee_bps, 0);
    register(&ctx, &no_fee_invoice, AMOUNT, 0);

    // The first invoice keeps the fee frozen at registration.
    assert_eq!(client(&ctx).get_invoice(&invoice_id).unwrap().fee, FEE);
    // The second invoice was registered after the change.
    assert_eq!(client(&ctx).get_invoice(&no_fee_invoice).unwrap().fee, 0);

    client(&ctx).pay_invoice(&ctx.payer, &invoice_id);
    client(&ctx).pay_invoice(&ctx.payer, &no_fee_invoice);

    let tokens = token_client(&ctx);
    assert_eq!(tokens.balance(&ctx.payer), 100_000_000 - 2 * AMOUNT);
    assert_eq!(tokens.balance(&ctx.issuer), NET + AMOUNT);
    assert_eq!(tokens.balance(&ctx.treasury), FEE);

    assert_eq!(client(&ctx).get_stats().total_fees, FEE);
}

#[test]
fn test_set_fee_bps_rejects_invalid_fee() {
    let ctx = setup();

    let res = client(&ctx).try_set_fee_bps(&ctx.admin, &(MAX_FEE_BPS + 1));
    assert_eq!(res, Err(Ok(ContractError::InvalidFee)));
    assert_eq!(client(&ctx).get_config().fee_bps, FEE_BPS);
}

#[test]
fn test_set_treasury_routes_new_fees() {
    let ctx = setup();
    let new_treasury = Address::generate(&ctx.env);
    let invoice_id = sample_invoice_id(&ctx.env, 9);

    token_admin(&ctx).mint(&ctx.payer, &100_000_000);
    register(&ctx, &invoice_id, AMOUNT, 0);

    client(&ctx).set_treasury(&ctx.admin, &new_treasury);
    assert_eq!(client(&ctx).get_config().treasury, new_treasury);

    client(&ctx).pay_invoice(&ctx.payer, &invoice_id);

    let tokens = token_client(&ctx);
    assert_eq!(tokens.balance(&ctx.treasury), 0);
    assert_eq!(tokens.balance(&new_treasury), FEE);
}

#[test]
fn test_record_direct_settlement_success() {
    let ctx = setup();
    let invoice_id = sample_invoice_id(&ctx.env, 10);
    let payment_ref = sample_hash(&ctx.env, 0xbb);

    register(&ctx, &invoice_id, AMOUNT, 0);

    // Only the issuer can reconcile a Classic payment.
    let stranger = Address::generate(&ctx.env);
    assert_eq!(
        client(&ctx).try_record_direct_settlement(&stranger, &invoice_id, &payment_ref, &AMOUNT),
        Err(Ok(ContractError::Unauthorized))
    );

    // Underpayment is rejected.
    assert_eq!(
        client(&ctx).try_record_direct_settlement(
            &ctx.issuer,
            &invoice_id,
            &payment_ref,
            &(AMOUNT - 1)
        ),
        Err(Ok(ContractError::InsufficientPayment))
    );

    ctx.env.ledger().set_timestamp(1_729_376_000);
    client(&ctx).record_direct_settlement(&ctx.issuer, &invoice_id, &payment_ref, &AMOUNT);

    let record = client(&ctx).get_invoice(&invoice_id).unwrap();
    assert_eq!(record.status, InvoiceStatus::Paid);
    assert_eq!(record.settled_at, 1_729_376_000);
    assert_eq!(record.payment_ref, payment_ref);
    assert_eq!(record.paid_amount, AMOUNT);
    // No fee can be collected from a Classic payment.
    assert_eq!(record.fee, 0);

    let stats = client(&ctx).get_stats();
    assert_eq!(stats.total_settled, 1);
    assert_eq!(stats.total_volume, AMOUNT);
    assert_eq!(stats.total_fees, 0);

    // Re-settling and paying afterwards are rejected.
    assert_eq!(
        client(&ctx).try_record_direct_settlement(&ctx.issuer, &invoice_id, &payment_ref, &AMOUNT,),
        Err(Ok(ContractError::AlreadyPaid))
    );
    assert_eq!(
        client(&ctx).try_pay_invoice(&ctx.payer, &invoice_id),
        Err(Ok(ContractError::AlreadyPaid))
    );
}

#[test]
fn test_cancel_invoice_lifecycle() {
    let ctx = setup();
    let invoice_id = sample_invoice_id(&ctx.env, 11);

    register(&ctx, &invoice_id, AMOUNT, 0);

    let stranger = Address::generate(&ctx.env);
    assert_eq!(
        client(&ctx).try_cancel_invoice(&stranger, &invoice_id),
        Err(Ok(ContractError::Unauthorized))
    );

    client(&ctx).cancel_invoice(&ctx.issuer, &invoice_id);

    let record = client(&ctx).get_invoice(&invoice_id).unwrap();
    assert_eq!(record.status, InvoiceStatus::Cancelled);
    assert_eq!(client(&ctx).get_stats().total_cancelled, 1);

    let payment_ref = sample_hash(&ctx.env, 0xcc);
    assert_eq!(
        client(&ctx).try_pay_invoice(&ctx.payer, &invoice_id),
        Err(Ok(ContractError::AlreadyCancelled))
    );
    assert_eq!(
        client(&ctx).try_cancel_invoice(&ctx.issuer, &invoice_id),
        Err(Ok(ContractError::AlreadyCancelled))
    );
    assert_eq!(
        client(&ctx).try_record_direct_settlement(&ctx.issuer, &invoice_id, &payment_ref, &AMOUNT,),
        Err(Ok(ContractError::AlreadyCancelled))
    );
}

#[test]
fn test_non_existent_invoice_operations_fail() {
    let ctx = setup();
    let missing_id = sample_invoice_id(&ctx.env, 99);
    let payment_ref = sample_hash(&ctx.env, 99);

    assert_eq!(client(&ctx).get_invoice(&missing_id), None);

    assert_eq!(
        client(&ctx).try_pay_invoice(&ctx.payer, &missing_id),
        Err(Ok(ContractError::InvoiceNotFound))
    );
    assert_eq!(
        client(&ctx).try_cancel_invoice(&ctx.issuer, &missing_id),
        Err(Ok(ContractError::InvoiceNotFound))
    );
    assert_eq!(
        client(&ctx).try_record_direct_settlement(&ctx.issuer, &missing_id, &payment_ref, &AMOUNT,),
        Err(Ok(ContractError::InvoiceNotFound))
    );
}

#[test]
fn test_pause_blocks_settlement_but_not_cancellation() {
    let ctx = setup();
    let invoice_id = sample_invoice_id(&ctx.env, 12);
    let other_id = sample_invoice_id(&ctx.env, 13);

    token_admin(&ctx).mint(&ctx.payer, &100_000_000);
    register(&ctx, &invoice_id, AMOUNT, 0);

    client(&ctx).set_paused(&ctx.admin, &true);
    assert!(client(&ctx).get_config().paused);

    let res = client(&ctx).try_register_invoice(
        &ctx.issuer,
        &other_id,
        &AMOUNT,
        &ctx.token,
        &sample_hash(&ctx.env, 13),
        &0,
    );
    assert_eq!(res, Err(Ok(ContractError::ContractPaused)));

    assert_eq!(
        client(&ctx).try_pay_invoice(&ctx.payer, &invoice_id),
        Err(Ok(ContractError::ContractPaused))
    );
    assert_eq!(
        client(&ctx).try_record_direct_settlement(
            &ctx.issuer,
            &invoice_id,
            &sample_hash(&ctx.env, 14),
            &AMOUNT,
        ),
        Err(Ok(ContractError::ContractPaused))
    );

    // Merchants can always withdraw stale commitments.
    client(&ctx).cancel_invoice(&ctx.issuer, &invoice_id);

    client(&ctx).set_paused(&ctx.admin, &false);
    assert!(!client(&ctx).get_config().paused);
}

#[test]
fn test_transfer_admin() {
    let ctx = setup();
    let new_admin = Address::generate(&ctx.env);

    assert_eq!(
        client(&ctx).try_set_paused(&new_admin, &true),
        Err(Ok(ContractError::Unauthorized))
    );

    client(&ctx).transfer_admin(&ctx.admin, &new_admin);
    assert_eq!(client(&ctx).get_admin(), new_admin);

    assert_eq!(
        client(&ctx).try_set_paused(&ctx.admin, &true),
        Err(Ok(ContractError::Unauthorized))
    );
    client(&ctx).set_paused(&new_admin, &true);
    assert!(client(&ctx).get_config().paused);
}

#[test]
fn test_issuer_invoice_pagination() {
    let ctx = setup();
    let ids: [BytesN<32>; 5] = [
        sample_invoice_id(&ctx.env, 20),
        sample_invoice_id(&ctx.env, 21),
        sample_invoice_id(&ctx.env, 22),
        sample_invoice_id(&ctx.env, 23),
        sample_invoice_id(&ctx.env, 24),
    ];

    for id in &ids {
        register(&ctx, id, AMOUNT, 0);
    }

    let c = client(&ctx);
    assert_eq!(c.get_issuer_invoice_count(&ctx.issuer), 5);

    let page = c.get_issuer_invoices(&ctx.issuer, &1, &2);
    assert_eq!(page.len(), 2);
    assert_eq!(page.get(0).unwrap(), ids[1]);
    assert_eq!(page.get(1).unwrap(), ids[2]);

    // The final page is clamped to the available range.
    let tail = c.get_issuer_invoices(&ctx.issuer, &4, &10);
    assert_eq!(tail.len(), 1);
    assert_eq!(tail.get(0).unwrap(), ids[4]);

    assert_eq!(c.get_issuer_invoices(&ctx.issuer, &5, &2).len(), 0);

    assert_eq!(
        c.try_get_issuer_invoices(&ctx.issuer, &0, &0),
        Err(Ok(ContractError::InvalidPageSize))
    );
    assert_eq!(
        c.try_get_issuer_invoices(&ctx.issuer, &0, &(MAX_PAGE_SIZE + 1)),
        Err(Ok(ContractError::InvalidPageSize))
    );

    let stranger = Address::generate(&ctx.env);
    assert_eq!(c.get_issuer_invoice_count(&stranger), 0);
    assert_eq!(c.get_issuer_invoices(&stranger, &0, &10).len(), 0);
}
