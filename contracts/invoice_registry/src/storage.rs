use soroban_sdk::{panic_with_error, Address, BytesN, Env, Vec};

use crate::errors::ContractError;
use crate::types::{Config, DataKey, InvoiceRecord, Stats};

/// Number of ledgers before an entry's TTL is extended (~1 day at 5s/ledger).
pub const TTL_THRESHOLD: u32 = 17_280;

/// Ledger the entry's TTL is extended to (~30 days at 5s/ledger).
pub const TTL_EXTEND_TO: u32 = 518_400;

/// Extends instance storage so configuration and counters never archive
/// between calls. Invoked from every state-changing entrypoint.
pub fn bump_instance(env: &Env) {
    env.storage()
        .instance()
        .extend_ttl(TTL_THRESHOLD, TTL_EXTEND_TO);
}

/// Reads the contract configuration.
///
/// The constructor always writes it, so a missing entry means the contract was
/// deployed with a Wasm that never ran a constructor.
pub fn config(env: &Env) -> Config {
    env.storage()
        .instance()
        .get(&DataKey::Config)
        .unwrap_or_else(|| panic_with_error!(env, ContractError::NotInitialized))
}

pub fn set_config(env: &Env, config: &Config) {
    env.storage().instance().set(&DataKey::Config, config);
    bump_instance(env);
}

pub fn stats(env: &Env) -> Stats {
    env.storage()
        .instance()
        .get(&DataKey::Stats)
        .unwrap_or_default()
}

pub fn set_stats(env: &Env, stats: &Stats) {
    env.storage().instance().set(&DataKey::Stats, stats);
    bump_instance(env);
}

pub fn has_invoice(env: &Env, invoice_id: &BytesN<32>) -> bool {
    env.storage()
        .persistent()
        .has(&DataKey::Invoice(invoice_id.clone()))
}

pub fn get_invoice(env: &Env, invoice_id: &BytesN<32>) -> Option<InvoiceRecord> {
    let key = DataKey::Invoice(invoice_id.clone());
    let record: Option<InvoiceRecord> = env.storage().persistent().get(&key);
    if record.is_some() {
        env.storage()
            .persistent()
            .extend_ttl(&key, TTL_THRESHOLD, TTL_EXTEND_TO);
    }
    record
}

pub fn set_invoice(env: &Env, invoice_id: &BytesN<32>, record: &InvoiceRecord) {
    let key = DataKey::Invoice(invoice_id.clone());
    env.storage().persistent().set(&key, record);
    env.storage()
        .persistent()
        .extend_ttl(&key, TTL_THRESHOLD, TTL_EXTEND_TO);
}

/// Appends an invoice id to the issuer's index so merchants can enumerate
/// their own commitments without scanning the ledger.
pub fn append_issuer_invoice(env: &Env, issuer: &Address, invoice_id: &BytesN<32>) {
    let key = DataKey::IssuerInvoices(issuer.clone());
    let mut ids: Vec<BytesN<32>> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or_else(|| Vec::new(env));
    ids.push_back(invoice_id.clone());
    env.storage().persistent().set(&key, &ids);
    env.storage()
        .persistent()
        .extend_ttl(&key, TTL_THRESHOLD, TTL_EXTEND_TO);
}

pub fn issuer_invoice_count(env: &Env, issuer: &Address) -> u32 {
    let key = DataKey::IssuerInvoices(issuer.clone());
    let ids: Option<Vec<BytesN<32>>> = env.storage().persistent().get(&key);
    match ids {
        Some(ids) => {
            env.storage()
                .persistent()
                .extend_ttl(&key, TTL_THRESHOLD, TTL_EXTEND_TO);
            ids.len()
        }
        None => 0,
    }
}

/// Returns a page of an issuer's invoice ids, clamped to the available range.
pub fn issuer_invoices_page(
    env: &Env,
    issuer: &Address,
    offset: u32,
    limit: u32,
) -> Vec<BytesN<32>> {
    let key = DataKey::IssuerInvoices(issuer.clone());
    let ids: Vec<BytesN<32>> = match env.storage().persistent().get(&key) {
        Some(ids) => {
            env.storage()
                .persistent()
                .extend_ttl(&key, TTL_THRESHOLD, TTL_EXTEND_TO);
            ids
        }
        None => return Vec::new(env),
    };

    let total = ids.len();
    let mut page = Vec::new(env);
    if offset >= total {
        return page;
    }

    let end = core::cmp::min(offset.saturating_add(limit), total);
    let mut i = offset;
    while i < end {
        page.push_back(ids.get_unchecked(i));
        i += 1;
    }
    page
}
