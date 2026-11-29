use soroban_sdk::{contractevent, Address, BytesN};

/// Emitted once, from the constructor, when the contract is deployed.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Initialized {
    #[topic]
    pub admin: Address,
    pub treasury: Address,
    pub fee_bps: u32,
}

/// Emitted when an issuer registers a new invoice commitment.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvoiceRegistered {
    #[topic]
    pub issuer: Address,
    #[topic]
    pub invoice_id: BytesN<32>,
    pub amount: i128,
    pub fee: i128,
    pub token: Address,
    pub content_hash: BytesN<32>,
    pub due_at: u64,
}

/// Emitted when a payer settles an invoice on-chain via SEP-41 transfer.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvoicePaid {
    #[topic]
    pub invoice_id: BytesN<32>,
    #[topic]
    pub payer: Address,
    pub issuer: Address,
    pub amount: i128,
    pub fee: i128,
    pub payment_ref: BytesN<32>,
    pub settled_at: u64,
}

/// Emitted when an issuer reconciles a verified Stellar Classic payment.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DirectSettlementRecorded {
    #[topic]
    pub invoice_id: BytesN<32>,
    #[topic]
    pub issuer: Address,
    pub payment_ref: BytesN<32>,
    pub paid_amount: i128,
    pub settled_at: u64,
}

/// Emitted when an issuer cancels an unpaid invoice.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvoiceCancelled {
    #[topic]
    pub invoice_id: BytesN<32>,
    #[topic]
    pub issuer: Address,
}

/// Emitted when the admin pauses or unpauses settlement.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PauseChanged {
    #[topic]
    pub admin: Address,
    pub paused: bool,
}

/// Emitted when the admin changes the platform fee.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FeeChanged {
    #[topic]
    pub admin: Address,
    pub previous_fee_bps: u32,
    pub new_fee_bps: u32,
}

/// Emitted when the admin changes the treasury address.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreasuryChanged {
    #[topic]
    pub admin: Address,
    pub treasury: Address,
}

/// Emitted when the admin role is handed over.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AdminChanged {
    #[topic]
    pub previous_admin: Address,
    #[topic]
    pub new_admin: Address,
}

/// Emitted when the contract Wasm is upgraded.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContractUpgraded {
    #[topic]
    pub admin: Address,
    pub new_wasm_hash: BytesN<32>,
    pub new_version: u32,
}
