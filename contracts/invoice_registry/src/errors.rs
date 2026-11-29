use soroban_sdk::contracterror;

/// Canonical error codes returned by the `InvoiceRegistry` contract.
///
/// Codes are stable and part of the public interface: integrations may match
/// on them, so new variants must always be appended.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum ContractError {
    /// The caller is not the invoice issuer or the contract admin.
    Unauthorized = 1,
    /// The amount is zero or negative.
    InvalidAmount = 2,
    /// An invoice with this id has already been registered.
    InvoiceAlreadyExists = 3,
    /// No invoice exists for this id.
    InvoiceNotFound = 4,
    /// The invoice has already been settled.
    AlreadyPaid = 5,
    /// The invoice has already been cancelled.
    AlreadyCancelled = 6,
    /// The SEP-41 token transfer failed.
    TransferFailed = 7,
    /// Registrations and settlements are disabled while the contract is paused.
    ContractPaused = 8,
    /// The requested fee exceeds [`crate::types::MAX_FEE_BPS`].
    InvalidFee = 9,
    /// `due_at` is in the past, or equal to the current ledger timestamp.
    InvalidDueDate = 10,
    /// The invoice passed its `due_at` timestamp before settlement.
    InvoiceExpired = 11,
    /// A direct settlement reported less than the invoiced amount.
    InsufficientPayment = 12,
    /// The contract has not been initialized with a constructor call.
    NotInitialized = 13,
    /// The requested page size is out of range.
    InvalidPageSize = 14,
}
