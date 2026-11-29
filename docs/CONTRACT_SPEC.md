# Soroban Invoice Registry — Contract Specification & Integration Interface

**Repository:** `bill-generator-contracts`  
**Crate:** `invoice_registry`  
**Contract Version:** `0.2.0`  
**Target Runtime:** Soroban Protocol 30 (`soroban-sdk = "30.0.0"`)  
**Build Toolchain:** Rust `stable` with `wasm32v1-none`, `stellar-cli` v30.0.0+  
**Cross-References:**
- Backend API Specification: [`bill-generator-backend/openapi.yaml`](../../bill-generator-backend/openapi.yaml)
- Frontend Integration Specification: [`bill-generator-frontend/docs/INTEGRATION_SPEC.md`](../../bill-generator-frontend/docs/INTEGRATION_SPEC.md)
- Root Project Plan: [`PROJECT_PLAN.md`](../../PROJECT_PLAN.md)

---

## 1. Overview & Purpose

The `InvoiceRegistry` smart contract acts as the on-chain settlement agent and immutable proof-of-issuance anchor for the StellarBills platform.

### Core Principles
1. **Zero Customer PII On-Chain:** Customer names, addresses, emails, line-item descriptions, and tax numbers are strictly prohibited from on-chain storage.
2. **Cryptographic Proof of Issuance:** Each invoice anchors a 32-byte SHA-256 digest of its canonical JSON representation (RFC 8785) at registration.
3. **Dual Settlement Support:**
   - **Soroban-Native Settlement (`pay_invoice`):** The contract acts as the atomic settlement coordinator, transferring SEP-41 tokens from payer to issuer (net) and to the treasury (platform fee) in one invocation, then marking the invoice `Paid`.
   - **Direct Stellar L1 Reconciliation (`record_direct_settlement`):** For invoices paid via Stellar Classic L1 (XLM or classic trustline assets with invoice memo), the issuer commits the verified 32-byte transaction hash and the amount received, reconciling the registry without moving tokens.
4. **Permanent Replay Protection:** Invoices cannot be re-registered, re-paid, or modified once a terminal status is reached.
5. **Operational Controls:** A configurable platform fee, a pause switch, and a Wasm upgrade path are gated behind the contract admin.

---

## 2. Canonical Data Models & Identifiers

### 2.1 Canonical Invoice Identifier (`invoice_id`)
To ensure zero collisions and mathematical reproducibility across the backend, frontend, and smart contract, the canonical on-chain `invoice_id` is defined as:

$$\text{invoice\_id} = \text{SHA-256}\left(\text{"stellar-invoice:"} \,+\, \text{merchant\_id\_uuid} \,+\, \text{":"} \,+\, \text{invoice\_number}\right)$$

- **Type in Rust:** `BytesN<32>`
- **Type in TypeScript / REST API:** 64-character lowercase hex string (prefixed with `0x` in JSON payloads, e.g. `0xa1b2c3...`).
- **Example:** For merchant `b6e12e3e-4b2a-4a5f-8c3b-123456789abc` and invoice `INV-2026-0001`, the input string is `stellar-invoice:b6e12e3e-4b2a-4a5f-8c3b-123456789abc:INV-2026-0001`. Its SHA-256 digest is the canonical 32-byte identifier.

### 2.2 Asset Representation
In Soroban, all assets are represented by an `Address`:
- **Native XLM:** Represented via the Stellar Asset Contract (SAC) address for native XLM (Testnet SAC: `CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC`).
- **Stellar Classic Issued Assets:** Represented by their deployed SAC address (`stellar contract asset deploy`).
- **Soroban SEP-41 Tokens:** Represented by the token contract's `Address` (starts with `C...`).

### 2.3 Amount Representation
- **Type in Rust:** `i128` (signed 128-bit integer, standard for Soroban token balances).
- **Scale:** Base minor token units according to the token's `decimals()` contract property (e.g. 7 decimals for XLM/SAC stroops, 6 decimals for standard USDC).
- Negative or zero amounts are rejected with `ContractError::InvalidAmount`.

### 2.4 State Model (`InvoiceStatus`)
```rust
#[contracttype]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum InvoiceStatus {
    Unpaid = 0,
    Paid = 1,
    Cancelled = 2,
}
```

### 2.5 Storage Data Structure (`InvoiceRecord`)
```rust
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvoiceRecord {
    pub issuer: Address,          // Merchant Stellar Address
    pub payer: Option<Address>,   // On-chain payer; None for Classic settlements
    pub amount: i128,             // Gross amount owed, in token minor units
    pub fee: i128,                // Platform fee frozen at registration
    pub token: Address,           // SEP-41 / SAC payment token address
    pub content_hash: BytesN<32>, // SHA-256 hash of RFC 8785 canonical invoice JSON
    pub status: InvoiceStatus,    // Current on-chain lifecycle state
    pub payment_ref: BytesN<32>,  // Settlement receipt or zeroes while unpaid
    pub created_at: u64,          // Ledger timestamp at registration
    pub due_at: u64,              // Expiry timestamp, or 0 for no expiry
    pub settled_at: u64,          // Ledger timestamp when marked Paid
    pub paid_amount: i128,        // Amount actually settled
}
```

### 2.6 Contract Configuration (`Config`)
```rust
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Config {
    pub admin: Address,    // Admin address
    pub treasury: Address, // Recipient of the platform fee
    pub fee_bps: u32,      // Fee for newly registered invoices, in basis points
    pub paused: bool,      // When true, registrations and settlements are rejected
    pub version: u32,      // Schema / upgrade counter
}
```

### 2.7 Aggregate Counters (`Stats`)
```rust
#[contracttype]
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Stats {
    pub total_invoices: u32,
    pub total_settled: u32,
    pub total_cancelled: u32,
    pub total_volume: i128, // Gross settled value (mixed tokens, informational)
    pub total_fees: i128,   // Fees accrued through on-chain settlement
}
```

### 2.8 Storage Keys & Constants
```rust
#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Config,                    // Instance: Config
    Stats,                     // Instance: Stats
    Invoice(BytesN<32>),       // Persistent: InvoiceRecord
    IssuerInvoices(Address),   // Persistent: ordered Vec<BytesN<32>> per issuer
}

pub const MAX_FEE_BPS: u32 = 1_000;         // 10% ceiling
pub const BPS_DENOMINATOR: i128 = 10_000;
pub const MAX_PAGE_SIZE: u32 = 50;

// Persistent / instance storage lifecycle thresholds:
pub const TTL_THRESHOLD: u32 = 17_280;  // ~1 day (at 5 seconds per ledger)
pub const TTL_EXTEND_TO: u32 = 518_400; // ~30 days
```

Invoice records, issuer indexes, config and stats have their TTL extended on every read and write. Every state-changing entrypoint also bumps instance storage.

---

## 3. Contract Interface Specification

```rust
#[contract]
pub struct InvoiceRegistry;

#[contractimpl]
impl InvoiceRegistry {
    /// Runs once at deployment, atomically with contract creation.
    ///
    /// # Errors
    /// * `InvalidFee` if `fee_bps > MAX_FEE_BPS`.
    pub fn __constructor(
        env: Env,
        admin: Address,
        treasury: Address,
        fee_bps: u32,
    ) -> Result<(), ContractError>;

    /// Registers a new invoice commitment on-chain.
    ///
    /// # Requirements
    /// * `issuer.require_auth()` is enforced.
    /// * The contract is not paused.
    /// * `amount > 0`.
    /// * `due_at == 0` or `due_at > ledger.timestamp()`.
    /// * `invoice_id` must not already exist.
    pub fn register_invoice(
        env: Env,
        issuer: Address,
        invoice_id: BytesN<32>,
        amount: i128,
        token: Address,
        content_hash: BytesN<32>,
        due_at: u64,
    ) -> Result<(), ContractError>;

    /// Settles an invoice using a SEP-41 transfer.
    ///
    /// # Requirements
    /// * `payer.require_auth()` is enforced.
    /// * The contract is not paused.
    /// * `invoice_id` exists and is `Unpaid`.
    /// * The invoice has not passed `due_at`.
    /// * Transfers `amount - fee` from `payer` to `invoice.issuer` and `fee`
    ///   from `payer` to `Config.treasury`.
    /// * Transitions status to `Paid`, recording `payer`, `payment_ref`,
    ///   `settled_at` and `paid_amount`.
    pub fn pay_invoice(
        env: Env,
        payer: Address,
        invoice_id: BytesN<32>,
    ) -> Result<(), ContractError>;

    /// Reconciles an invoice paid directly on Stellar Classic.
    ///
    /// # Requirements
    /// * `issuer.require_auth()` is enforced and must be the invoice issuer.
    /// * The contract is not paused.
    /// * `invoice_id` exists and is `Unpaid`.
    /// * `paid_amount >= invoice.amount`.
    /// * No tokens move. `fee` is set to zero, and `payment_ref`,
    ///   `paid_amount` and `settled_at` are recorded.
    pub fn record_direct_settlement(
        env: Env,
        issuer: Address,
        invoice_id: BytesN<32>,
        payment_ref: BytesN<32>,
        paid_amount: i128,
    ) -> Result<(), ContractError>;

    /// Cancels an unpaid invoice.
    ///
    /// # Requirements
    /// * `issuer.require_auth()` is enforced and must be the invoice issuer.
    /// * `invoice_id` exists and is `Unpaid`.
    /// * Cancellation remains available while the contract is paused.
    pub fn cancel_invoice(
        env: Env,
        issuer: Address,
        invoice_id: BytesN<32>,
    ) -> Result<(), ContractError>;

    /// Pauses or resumes registrations and settlements. Admin only.
    pub fn set_paused(env: Env, admin: Address, paused: bool) -> Result<(), ContractError>;

    /// Updates the fee applied to invoices registered from now on. Admin only.
    ///
    /// # Errors
    /// * `InvalidFee` if `fee_bps > MAX_FEE_BPS`.
    pub fn set_fee_bps(env: Env, admin: Address, fee_bps: u32) -> Result<(), ContractError>;

    /// Updates the platform-fee recipient. Admin only.
    pub fn set_treasury(
        env: Env,
        admin: Address,
        treasury: Address,
    ) -> Result<(), ContractError>;

    /// Hands the admin role to `new_admin`. Both addresses must authorize.
    pub fn transfer_admin(
        env: Env,
        admin: Address,
        new_admin: Address,
    ) -> Result<(), ContractError>;

    /// Upgrades the contract Wasm and increments `Config.version`. Admin only.
    pub fn upgrade(
        env: Env,
        admin: Address,
        new_wasm_hash: BytesN<32>,
    ) -> Result<(), ContractError>;

    /// Returns an invoice record, extending its TTL on read.
    pub fn get_invoice(env: Env, invoice_id: BytesN<32>) -> Option<InvoiceRecord>;

    /// Returns the contract configuration.
    pub fn get_config(env: Env) -> Config;

    /// Returns the contract admin address.
    pub fn get_admin(env: Env) -> Address;

    /// Returns aggregate counters.
    pub fn get_stats(env: Env) -> Stats;

    /// Returns the number of invoices registered by an issuer.
    pub fn get_issuer_invoice_count(env: Env, issuer: Address) -> u32;

    /// Returns one page of an issuer's invoice ids.
    ///
    /// # Errors
    /// * `InvalidPageSize` if `limit == 0` or `limit > MAX_PAGE_SIZE`.
    pub fn get_issuer_invoices(
        env: Env,
        issuer: Address,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<BytesN<32>>, ContractError>;
}
```

### 3.1 Generated Client Behaviour

The SDK 30 TypeScript/Rust clients expose two forms for fallible entrypoints:

- `method(...)` returns the success type directly (e.g. `()`, `Vec<BytesN<32>>`) and panics/traps if the contract returns an error.
- `try_method(...)` returns the full result, allowing errors to be inspected programmatically (the form used by the test suite).

Read-only getters never return `Result`.

---

## 4. Lifecycle State Transitions & Invariants

```mermaid
stateDiagram-v2
    [*] --> Unpaid : __constructor + register_invoice (issuer.require_auth)
    Unpaid --> Paid : pay_invoice (payer.require_auth + token transfers)
    Unpaid --> Paid : record_direct_settlement (issuer.require_auth)
    Unpaid --> Cancelled : cancel_invoice (issuer.require_auth)

    Paid --> [*] : Terminal State (Immutable)
    Cancelled --> [*] : Terminal State (Immutable)
```

### Invariants
1. **Immutability of Terminal States:** Once `InvoiceRecord.status` is `Paid` or `Cancelled`, no further mutations are allowed. Subsequent calls to `pay_invoice`, `record_direct_settlement`, or `cancel_invoice` fail with `ContractError::AlreadyPaid` or `ContractError::AlreadyCancelled`.
2. **Duplicate Protection:** Registering an existing `invoice_id` fails with `ContractError::InvoiceAlreadyExists`.
3. **Amount Protection:** In `pay_invoice`, the transferred amount is strictly read from storage (`record.amount`), preventing front-end price tampering.
4. **Frozen Fees:** `InvoiceRecord.fee` is computed as `floor(amount * fee_bps / 10_000)` at registration. Later `set_fee_bps` calls never alter existing invoices.
5. **Zero Fee On Classic Reconciliation:** `record_direct_settlement` zeroes the invoice fee because the fee cannot be collected inside that call; fee settlement for Classic payments is handled off-chain.
6. **Expiry:** When `due_at != 0`, `pay_invoice` fails with `ContractError::InvoiceExpired` once `ledger.timestamp() > due_at`. Direct settlement is not blocked by expiry because the L1 payment may already have happened.
7. **Pause Semantics:** While `Config.paused` is true, `register_invoice`, `pay_invoice` and `record_direct_settlement` fail with `ContractError::ContractPaused`. `cancel_invoice` and all read-only methods remain available.
8. **Admin Authority:** Only `Config.admin` may call `set_paused`, `set_fee_bps`, `set_treasury`, `transfer_admin` and `upgrade`. `transfer_admin` requires authorization from both the old and the new admin.
9. **Single Initialization:** The constructor runs exactly once, atomically with deployment, so the contract can never be re-initialized.

---

## 5. Contract Errors & Event Specification

### 5.1 Error Codes (`ContractError`)
Codes are stable and part of the public interface. New variants must be appended.

```rust
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum ContractError {
    Unauthorized = 1,
    InvalidAmount = 2,
    InvoiceAlreadyExists = 3,
    InvoiceNotFound = 4,
    AlreadyPaid = 5,
    AlreadyCancelled = 6,
    TransferFailed = 7,
    ContractPaused = 8,
    InvalidFee = 9,
    InvalidDueDate = 10,
    InvoiceExpired = 11,
    InsufficientPayment = 12,
    NotInitialized = 13,
    InvalidPageSize = 14,
}
```

### 5.2 Emitted Events
Events use `#[contractevent]`. The first topic is the snake-cased struct name; `#[topic]` fields follow in declaration order. Remaining fields are event data.

| Event Struct | Topics | Data Payload | Trigger Condition |
| :--- | :--- | :--- | :--- |
| `Initialized` | `("initialized", admin)` | `treasury: Address`, `fee_bps: u32` | Constructor runs at deployment. |
| `InvoiceRegistered` | `("invoice_registered", issuer, invoice_id)` | `amount: i128`, `fee: i128`, `token: Address`, `content_hash: BytesN<32>`, `due_at: u64` | Invoice registered. |
| `InvoicePaid` | `("invoice_paid", invoice_id, payer)` | `issuer: Address`, `amount: i128`, `fee: i128`, `payment_ref: BytesN<32>`, `settled_at: u64` | Paid via Soroban token transfer. |
| `DirectSettlementRecorded` | `("direct_settlement_recorded", invoice_id, issuer)` | `payment_ref: BytesN<32>`, `paid_amount: i128`, `settled_at: u64` | Reconciled after direct L1 payment. |
| `InvoiceCancelled` | `("invoice_cancelled", invoice_id, issuer)` | none | Invoice cancelled. |
| `PauseChanged` | `("pause_changed", admin)` | `paused: bool` | Admin pauses or resumes. |
| `FeeChanged` | `("fee_changed", admin)` | `previous_fee_bps: u32`, `new_fee_bps: u32` | Admin changes the fee. |
| `TreasuryChanged` | `("treasury_changed", admin)` | `treasury: Address` | Admin changes the treasury. |
| `AdminChanged` | `("admin_changed", previous_admin, new_admin)` | none | Admin role handed over. |
| `ContractUpgraded` | `("contract_upgraded", admin)` | `new_wasm_hash: BytesN<32>`, `new_version: u32` | Contract Wasm upgraded. |

---

## 6. How Backend & Off-Chain Systems Verify On-Chain State

The backend interacts with the smart contract via **Soroban RPC** (`@stellar/stellar-sdk` `rpc.Server`):

### 6.1 Verifying `pay_invoice` Transactions
1. Payer submits a signed contract invocation and receives `transactionHash`.
2. Backend calls Soroban RPC:
   ```typescript
   const txResponse = await sorobanServer.getTransaction(transactionHash);
   ```
3. Backend validates:
   - `txResponse.status === 'SUCCESS'`
   - `txResponse.ledger > 0`
   - Contract events contain an `invoice_paid` topic whose `invoice_id` matches the expected id.

### 6.2 Reading Registry State Directly
A backend or external auditor can query the read-only functions without submitting a transaction:
```typescript
const contract = new Contract(INVOICE_REGISTRY_CONTRACT_ID);
const op = contract.call('get_invoice', xdr.ScVal.scvBytes(invoiceIdBuffer));
const result = await sorobanServer.simulateTransaction(dummyTxWithOp);
// Parses ScVal into the InvoiceRecord struct
```

Use `get_issuer_invoice_count` and `get_issuer_invoices` for merchant dashboards, `get_stats` for aggregate metrics, and `get_config` to read the current fee, treasury and pause state.

### 6.3 Fee Accounting
`pay_invoice` produces two token transfers in the same invocation: `amount - fee` to the issuer and `fee` to `Config.treasury`. Indexers should attribute both transfers to the invoice. For `record_direct_settlement`, the fee is zeroed and no tokens move; fee settlement is off-chain.

---

## 7. Build & TypeScript Client Bindings Strategy

Contracts built with `soroban-sdk` v30 **must** be built with `stellar-cli` v30.0.0+ so that the contract spec is shaken correctly. Plain `cargo build` is not a supported release build.

```bash
# 1. Install the toolchain and Wasm target
rustup target add wasm32v1-none
# Install stellar-cli v30.0.0 or newer

# 2. Build the optimized contract
stellar contract build
# Output: target/wasm32v1-none/release/invoice_registry.wasm

# 3. Generate TypeScript bindings
stellar contract bindings typescript \
  --wasm target/wasm32v1-none/release/invoice_registry.wasm \
  --id CA... \
  --output-dir packages/invoice-registry-client
```

The generated client package provides typed methods (`register_invoice`, `pay_invoice`, `get_invoice`, `get_issuer_invoices`, ...) and ScVal conversions for use in `bill-generator-backend` and `bill-generator-frontend`.
