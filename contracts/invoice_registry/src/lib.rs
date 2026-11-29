#![no_std]

mod errors;
mod events;
mod storage;
mod types;

#[cfg(test)]
mod test;

pub use errors::ContractError;
pub use types::{
    Config, DataKey, InvoiceRecord, InvoiceStatus, Stats, BPS_DENOMINATOR, MAX_FEE_BPS,
    MAX_PAGE_SIZE,
};

use soroban_sdk::{
    contract, contractimpl, token, Address, Bytes, BytesN, ContractExecutable, Env, MuxedAddress,
    Vec,
};

use events::{
    AdminChanged, ContractUpgraded, DirectSettlementRecorded, FeeChanged, Initialized,
    InvoiceCancelled, InvoicePaid, InvoiceRegistered, PauseChanged, TreasuryChanged,
};

/// StellarBills invoice commitment registry and settlement coordinator.
///
/// The contract stores privacy-preserving commitments (a 32-byte digest of the
/// canonical invoice payload) and coordinates settlement in SEP-41 tokens, or
/// reconciles settlements that happened on Stellar Classic. Customer details
/// and invoice documents are never written on-chain.
#[contract]
pub struct InvoiceRegistry;

#[contractimpl]
impl InvoiceRegistry {
    /// Runs once at deployment, atomically with contract creation.
    ///
    /// # Arguments
    /// * `admin` - Address allowed to pause, re-price, re-treasury and upgrade.
    /// * `treasury` - Address that receives the platform fee.
    /// * `fee_bps` - Platform fee in basis points, at most [`MAX_FEE_BPS`].
    ///
    /// # Errors
    /// * [`ContractError::InvalidFee`] if `fee_bps` exceeds [`MAX_FEE_BPS`].
    pub fn __constructor(
        env: Env,
        admin: Address,
        treasury: Address,
        fee_bps: u32,
    ) -> Result<(), ContractError> {
        if fee_bps > MAX_FEE_BPS {
            return Err(ContractError::InvalidFee);
        }

        let config = Config {
            admin: admin.clone(),
            treasury: treasury.clone(),
            fee_bps,
            paused: false,
            version: 1,
        };
        storage::set_config(&env, &config);
        storage::set_stats(&env, &Stats::default());

        Initialized {
            admin,
            treasury,
            fee_bps,
        }
        .publish(&env);

        Ok(())
    }

    /// Registers an invoice commitment on-chain.
    ///
    /// The platform fee is computed from the fee in force at registration and
    /// frozen into the record, so later fee changes never alter existing
    /// invoices.
    ///
    /// # Arguments
    /// * `issuer` - Merchant address; must authorize the call.
    /// * `invoice_id` - Canonical 32-byte invoice identifier.
    /// * `amount` - Gross amount owed, in the token's minor units.
    /// * `token` - SEP-41 token (or SAC) address used for settlement.
    /// * `content_hash` - SHA-256 digest of the canonical invoice payload.
    /// * `due_at` - Unix expiry timestamp, or `0` for no expiry.
    ///
    /// # Errors
    /// * [`ContractError::ContractPaused`] while the contract is paused.
    /// * [`ContractError::InvalidAmount`] if `amount <= 0`.
    /// * [`ContractError::InvalidDueDate`] if `due_at` is not in the future.
    /// * [`ContractError::InvoiceAlreadyExists`] if the id is already used.
    pub fn register_invoice(
        env: Env,
        issuer: Address,
        invoice_id: BytesN<32>,
        amount: i128,
        token: Address,
        content_hash: BytesN<32>,
        due_at: u64,
    ) -> Result<(), ContractError> {
        issuer.require_auth();
        storage::bump_instance(&env);

        let config = storage::config(&env);
        if config.paused {
            return Err(ContractError::ContractPaused);
        }
        if amount <= 0 {
            return Err(ContractError::InvalidAmount);
        }

        let now = env.ledger().timestamp();
        if due_at != 0 && due_at <= now {
            return Err(ContractError::InvalidDueDate);
        }
        if storage::has_invoice(&env, &invoice_id) {
            return Err(ContractError::InvoiceAlreadyExists);
        }

        let fee = (amount * config.fee_bps as i128) / BPS_DENOMINATOR;
        let record = InvoiceRecord {
            issuer: issuer.clone(),
            payer: None,
            amount,
            fee,
            token: token.clone(),
            content_hash: content_hash.clone(),
            status: InvoiceStatus::Unpaid,
            payment_ref: BytesN::from_array(&env, &[0u8; 32]),
            created_at: now,
            due_at,
            settled_at: 0,
            paid_amount: 0,
        };

        storage::set_invoice(&env, &invoice_id, &record);
        storage::append_issuer_invoice(&env, &issuer, &invoice_id);

        let mut stats = storage::stats(&env);
        stats.total_invoices += 1;
        storage::set_stats(&env, &stats);

        InvoiceRegistered {
            issuer,
            invoice_id,
            amount,
            fee,
            token,
            content_hash,
            due_at,
        }
        .publish(&env);

        Ok(())
    }

    /// Settles an invoice by transferring SEP-41 tokens from payer to issuer,
    /// and the platform fee from payer to treasury, in one atomic invocation.
    ///
    /// The invoice amount is always read from storage, never from the caller.
    /// State is written before the token calls (checks-effects-interactions);
    /// a failed transfer returns [`ContractError::TransferFailed`] and reverts
    /// the whole invocation, including the state change.
    ///
    /// # Errors
    /// * [`ContractError::ContractPaused`] while the contract is paused.
    /// * [`ContractError::InvoiceNotFound`] for unknown ids.
    /// * [`ContractError::AlreadyPaid`] / [`ContractError::AlreadyCancelled`]
    ///   for invoices in a terminal state.
    /// * [`ContractError::InvoiceExpired`] once `due_at` has passed.
    /// * [`ContractError::TransferFailed`] if either token transfer fails.
    pub fn pay_invoice(
        env: Env,
        payer: Address,
        invoice_id: BytesN<32>,
    ) -> Result<(), ContractError> {
        payer.require_auth();
        storage::bump_instance(&env);

        let config = storage::config(&env);
        if config.paused {
            return Err(ContractError::ContractPaused);
        }

        let mut record =
            storage::get_invoice(&env, &invoice_id).ok_or(ContractError::InvoiceNotFound)?;
        ensure_unpaid(&record)?;

        let now = env.ledger().timestamp();
        if record.due_at != 0 && now > record.due_at {
            return Err(ContractError::InvoiceExpired);
        }

        let payment_ref = settlement_receipt(&env, &invoice_id);
        let fee = record.fee;
        let net = record.amount - fee;
        let issuer = record.issuer.clone();
        let token = record.token.clone();

        record.status = InvoiceStatus::Paid;
        record.payer = Some(payer.clone());
        record.payment_ref = payment_ref.clone();
        record.settled_at = now;
        record.paid_amount = record.amount;
        storage::set_invoice(&env, &invoice_id, &record);

        let token_client = token::TokenClient::new(&env, &token);
        transfer(&token_client, &payer, &issuer, net)?;
        if fee > 0 {
            transfer(&token_client, &payer, &config.treasury, fee)?;
        }

        let mut stats = storage::stats(&env);
        stats.total_settled += 1;
        stats.total_volume += record.amount;
        stats.total_fees += fee;
        storage::set_stats(&env, &stats);

        InvoicePaid {
            invoice_id,
            payer,
            issuer,
            amount: record.amount,
            fee,
            payment_ref,
            settled_at: now,
        }
        .publish(&env);

        Ok(())
    }

    /// Reconciles an invoice that was paid directly on Stellar Classic
    /// (XLM or a trustline asset), after the issuer verified the L1 payment
    /// against the invoice memo.
    ///
    /// No tokens move here: the purpose is to anchor the verified payment
    /// reference on-chain so double payment is impossible. Because the
    /// platform fee cannot be collected from a Classic payment inside this
    /// call, `fee` is zeroed for the invoice and fee settlement is handled
    /// off-chain by the merchant agreement.
    ///
    /// # Errors
    /// * [`ContractError::ContractPaused`] while the contract is paused.
    /// * [`ContractError::InvoiceNotFound`] for unknown ids.
    /// * [`ContractError::Unauthorized`] if `issuer` is not the invoice issuer.
    /// * [`ContractError::AlreadyPaid`] / [`ContractError::AlreadyCancelled`].
    /// * [`ContractError::InsufficientPayment`] if `paid_amount < amount`.
    pub fn record_direct_settlement(
        env: Env,
        issuer: Address,
        invoice_id: BytesN<32>,
        payment_ref: BytesN<32>,
        paid_amount: i128,
    ) -> Result<(), ContractError> {
        issuer.require_auth();
        storage::bump_instance(&env);

        let config = storage::config(&env);
        if config.paused {
            return Err(ContractError::ContractPaused);
        }

        let mut record =
            storage::get_invoice(&env, &invoice_id).ok_or(ContractError::InvoiceNotFound)?;
        if record.issuer != issuer {
            return Err(ContractError::Unauthorized);
        }
        ensure_unpaid(&record)?;
        if paid_amount < record.amount {
            return Err(ContractError::InsufficientPayment);
        }

        let now = env.ledger().timestamp();
        record.status = InvoiceStatus::Paid;
        record.payment_ref = payment_ref.clone();
        record.settled_at = now;
        record.paid_amount = paid_amount;
        record.fee = 0;
        storage::set_invoice(&env, &invoice_id, &record);

        let mut stats = storage::stats(&env);
        stats.total_settled += 1;
        stats.total_volume += paid_amount;
        storage::set_stats(&env, &stats);

        DirectSettlementRecorded {
            invoice_id,
            issuer,
            payment_ref,
            paid_amount,
            settled_at: now,
        }
        .publish(&env);

        Ok(())
    }

    /// Cancels an unpaid invoice.
    ///
    /// Cancellation stays available while the contract is paused so merchants
    /// can always withdraw stale commitments.
    ///
    /// # Errors
    /// * [`ContractError::InvoiceNotFound`] for unknown ids.
    /// * [`ContractError::Unauthorized`] if `issuer` is not the invoice issuer.
    /// * [`ContractError::AlreadyPaid`] / [`ContractError::AlreadyCancelled`].
    pub fn cancel_invoice(
        env: Env,
        issuer: Address,
        invoice_id: BytesN<32>,
    ) -> Result<(), ContractError> {
        issuer.require_auth();
        storage::bump_instance(&env);

        let mut record =
            storage::get_invoice(&env, &invoice_id).ok_or(ContractError::InvoiceNotFound)?;
        if record.issuer != issuer {
            return Err(ContractError::Unauthorized);
        }
        ensure_unpaid(&record)?;

        record.status = InvoiceStatus::Cancelled;
        storage::set_invoice(&env, &invoice_id, &record);

        let mut stats = storage::stats(&env);
        stats.total_cancelled += 1;
        storage::set_stats(&env, &stats);

        InvoiceCancelled { invoice_id, issuer }.publish(&env);

        Ok(())
    }

    /// Pauses or resumes registrations and settlements. Cancellation and
    /// queries remain available. Admin only.
    pub fn set_paused(env: Env, admin: Address, paused: bool) -> Result<(), ContractError> {
        let mut config = authorize_admin(&env, &admin)?;
        config.paused = paused;
        storage::set_config(&env, &config);

        PauseChanged { admin, paused }.publish(&env);
        Ok(())
    }

    /// Updates the platform fee for invoices registered from now on.
    /// Existing invoices keep the fee frozen at their registration.
    ///
    /// # Errors
    /// * [`ContractError::InvalidFee`] if `fee_bps > MAX_FEE_BPS`.
    pub fn set_fee_bps(env: Env, admin: Address, fee_bps: u32) -> Result<(), ContractError> {
        let mut config = authorize_admin(&env, &admin)?;
        if fee_bps > MAX_FEE_BPS {
            return Err(ContractError::InvalidFee);
        }

        let previous_fee_bps = config.fee_bps;
        config.fee_bps = fee_bps;
        storage::set_config(&env, &config);

        FeeChanged {
            admin,
            previous_fee_bps,
            new_fee_bps: fee_bps,
        }
        .publish(&env);

        Ok(())
    }

    /// Updates the address that receives the platform fee. Admin only.
    pub fn set_treasury(env: Env, admin: Address, treasury: Address) -> Result<(), ContractError> {
        let mut config = authorize_admin(&env, &admin)?;
        config.treasury = treasury.clone();
        storage::set_config(&env, &config);

        TreasuryChanged { admin, treasury }.publish(&env);
        Ok(())
    }

    /// Hands the admin role to `new_admin`. Both addresses must authorize,
    /// so the role cannot be handed to an address that does not consent.
    pub fn transfer_admin(
        env: Env,
        admin: Address,
        new_admin: Address,
    ) -> Result<(), ContractError> {
        admin.require_auth();
        new_admin.require_auth();

        let mut config = storage::config(&env);
        if config.admin != admin {
            return Err(ContractError::Unauthorized);
        }

        let previous_admin = config.admin.clone();
        config.admin = new_admin.clone();
        storage::set_config(&env, &config);

        AdminChanged {
            previous_admin,
            new_admin,
        }
        .publish(&env);

        Ok(())
    }

    /// Upgrades the contract Wasm and increments the config version.
    /// Admin only; the new Wasm must already be uploaded to the network.
    pub fn upgrade(
        env: Env,
        admin: Address,
        new_wasm_hash: BytesN<32>,
    ) -> Result<(), ContractError> {
        let mut config = authorize_admin(&env, &admin)?;

        env.deployer()
            .update_current_contract(ContractExecutable::Wasm(new_wasm_hash.clone()));

        config.version += 1;
        let new_version = config.version;
        storage::set_config(&env, &config);

        ContractUpgraded {
            admin,
            new_wasm_hash,
            new_version,
        }
        .publish(&env);

        Ok(())
    }

    /// Returns an invoice record, extending its TTL on read.
    pub fn get_invoice(env: Env, invoice_id: BytesN<32>) -> Option<InvoiceRecord> {
        storage::get_invoice(&env, &invoice_id)
    }

    /// Returns the contract configuration.
    pub fn get_config(env: Env) -> Config {
        storage::config(&env)
    }

    /// Returns the contract admin address.
    pub fn get_admin(env: Env) -> Address {
        storage::config(&env).admin
    }

    /// Returns aggregate counters.
    pub fn get_stats(env: Env) -> Stats {
        storage::stats(&env)
    }

    /// Returns the number of invoices registered by an issuer.
    pub fn get_issuer_invoice_count(env: Env, issuer: Address) -> u32 {
        storage::issuer_invoice_count(&env, &issuer)
    }

    /// Returns one page of an issuer's invoice ids.
    ///
    /// # Errors
    /// * [`ContractError::InvalidPageSize`] if `limit` is `0` or above
    ///   [`MAX_PAGE_SIZE`].
    pub fn get_issuer_invoices(
        env: Env,
        issuer: Address,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<BytesN<32>>, ContractError> {
        if limit == 0 || limit > MAX_PAGE_SIZE {
            return Err(ContractError::InvalidPageSize);
        }
        Ok(storage::issuer_invoices_page(&env, &issuer, offset, limit))
    }
}

/// Rejects invoices that are no longer unpaid.
fn ensure_unpaid(record: &InvoiceRecord) -> Result<(), ContractError> {
    match record.status {
        InvoiceStatus::Unpaid => Ok(()),
        InvoiceStatus::Paid => Err(ContractError::AlreadyPaid),
        InvoiceStatus::Cancelled => Err(ContractError::AlreadyCancelled),
    }
}

/// Authorizes an admin-only call and returns the current configuration.
fn authorize_admin(env: &Env, admin: &Address) -> Result<Config, ContractError> {
    admin.require_auth();
    storage::bump_instance(env);

    let config = storage::config(env);
    if config.admin != *admin {
        return Err(ContractError::Unauthorized);
    }
    Ok(config)
}

/// Executes a SEP-41 transfer, mapping both invocation and token-level errors
/// to [`ContractError::TransferFailed`].
fn transfer(
    client: &token::TokenClient,
    from: &Address,
    to: &Address,
    amount: i128,
) -> Result<(), ContractError> {
    client
        .try_transfer(from, MuxedAddress::from(to.clone()), &amount)
        .map_err(|_| ContractError::TransferFailed)?
        .map_err(|_| ContractError::TransferFailed)?;
    Ok(())
}

/// Builds a deterministic settlement receipt for an on-chain payment:
/// `SHA-256(invoice_id || ledger_sequence || ledger_timestamp)`.
///
/// The invoice id is unique and an invoice can only be settled once, so the
/// digest uniquely identifies the settlement.
fn settlement_receipt(env: &Env, invoice_id: &BytesN<32>) -> BytesN<32> {
    let mut data = Bytes::new(env);
    data.extend_from_slice(&invoice_id.to_array());
    data.extend_from_slice(&env.ledger().sequence().to_be_bytes());
    data.extend_from_slice(&env.ledger().timestamp().to_be_bytes());
    env.crypto().sha256(&data).to_bytes()
}
