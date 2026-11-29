use soroban_sdk::{contracttype, Address, BytesN};

/// Platform fee ceiling, expressed in basis points (10%).
pub const MAX_FEE_BPS: u32 = 1_000;

/// Basis-point denominator used for fee arithmetic.
pub const BPS_DENOMINATOR: i128 = 10_000;

/// Maximum number of invoice identifiers returned by a single paginated query.
pub const MAX_PAGE_SIZE: u32 = 50;

/// Lifecycle status of an on-chain invoice commitment.
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum InvoiceStatus {
    /// Commitment registered, awaiting settlement.
    Unpaid = 0,
    /// Settled on-chain or reconciled against a verified Stellar Classic payment.
    Paid = 1,
    /// Withdrawn by the issuer before settlement.
    Cancelled = 2,
}

/// On-chain invoice record.
///
/// Only commitments and settlement metadata are stored: the customer name,
/// line items, tax identifiers and the invoice document itself never touch
/// the ledger. `content_hash` is the SHA-256 digest of the canonical
/// (RFC 8785) invoice payload, which lets any third party prove that the
/// document they hold is the one the issuer committed to.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvoiceRecord {
    /// Merchant that issued the invoice and receives the settled funds.
    pub issuer: Address,
    /// Account that settled the invoice on-chain, if any.
    pub payer: Option<Address>,
    /// Gross amount the payer owes, in the token's minor units.
    pub amount: i128,
    /// Platform fee frozen at registration time, in the token's minor units.
    pub fee: i128,
    /// SEP-41 token (or Stellar Asset Contract) used for settlement.
    pub token: Address,
    /// SHA-256 digest of the canonical invoice payload.
    pub content_hash: BytesN<32>,
    /// Current lifecycle status.
    pub status: InvoiceStatus,
    /// Settlement receipt digest, or all zeroes while unpaid.
    pub payment_ref: BytesN<32>,
    /// Ledger timestamp at registration.
    pub created_at: u64,
    /// Unix timestamp after which payment is rejected, or `0` for no expiry.
    pub due_at: u64,
    /// Ledger timestamp at settlement, or `0` while unpaid.
    pub settled_at: u64,
    /// Amount actually settled, in the token's minor units.
    pub paid_amount: i128,
}

/// Contract-wide configuration, held in instance storage.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Config {
    /// Address allowed to administer the contract.
    pub admin: Address,
    /// Address that receives the platform fee.
    pub treasury: Address,
    /// Platform fee in basis points, applied to invoices registered from now on.
    pub fee_bps: u32,
    /// When true, new registrations and settlements are rejected.
    pub paused: bool,
    /// Schema / upgrade counter, incremented on every `upgrade`.
    pub version: u32,
}

/// Aggregate counters for dashboards and audits.
#[contracttype]
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Stats {
    pub total_invoices: u32,
    pub total_settled: u32,
    pub total_cancelled: u32,
    /// Gross value settled, in token minor units (mixed tokens, informational).
    pub total_volume: i128,
    /// Fees accrued through on-chain settlement, in token minor units.
    pub total_fees: i128,
}

/// Storage keys used by the contract.
#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    /// Instance: [`Config`].
    Config,
    /// Instance: [`Stats`].
    Stats,
    /// Persistent: [`InvoiceRecord`] keyed by the canonical invoice id.
    Invoice(BytesN<32>),
    /// Persistent: ordered invoice ids registered by an issuer.
    IssuerInvoices(Address),
}
