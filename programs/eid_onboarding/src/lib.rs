//! eid_onboarding - escrow for success-based onboarding rewards.
//!
//! Roles
//!   employer  funds the vault and reviews submitted onboardings
//!   provider  submits onboardings and receives the reward
//!   employee  owns the wallet that was created during the onboarding
//!
//! Flow
//!   1. employer: initialize_agreement, then fund
//!   2. provider: submit_onboarding(employee wallet, evidence hash)
//!      -> one reward is reserved in the vault
//!   3. employer: approve_onboarding (pays the reward) or
//!                reject_onboarding  (releases the reservation)
//!   4. provider: claim_after_review_period if the employer stays silent
//!   5. provider: resubmit_onboarding after a rejection (limited)
//!   6. employer: withdraw_unreserved at any time, close_agreement at the end
//!
//! Privacy: only addresses, amounts, timestamps, status values and hashes are
//! stored. The evidence hash is the SHA-256 of an off-chain declaration that
//! contains a random nonce; no personal data must be written on-chain.
//!
//! The mint is expected to be a plain token without transfer fees (EURC).

use anchor_lang::prelude::*;
use anchor_spl::{
    associated_token::AssociatedToken,
    token_interface::{self, CloseAccount, Mint, TokenAccount, TokenInterface, TransferChecked},
};

declare_id!("ECwBiFN6qDbFqTGyZBbswjg3r6JBvHVXxFfHjsscN5kv");

pub const AGREEMENT_SEED: &[u8] = b"agreement";
pub const ONBOARDING_SEED: &[u8] = b"onboarding";
/// First submission plus two resubmissions per employee wallet.
pub const MAX_SUBMISSIONS_PER_EMPLOYEE: u8 = 3;

#[program]
pub mod eid_onboarding {
    use super::*;

    /// Employer creates one agreement instance for one provider.
    pub fn initialize_agreement(
        ctx: Context<InitializeAgreement>,
        agreement_id: u64,
        reward_per_onboarding: u64,
        max_onboardings: u32,
        submission_deadline: i64,
        review_period_secs: i64,
        terms_hash: [u8; 32],
    ) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;
        require!(reward_per_onboarding > 0, OnboardingError::InvalidParameter);
        require!(max_onboardings > 0, OnboardingError::InvalidParameter);
        require!(review_period_secs > 0, OnboardingError::InvalidParameter);
        require!(submission_deadline > now, OnboardingError::InvalidParameter);
        require_keys_neq!(
            ctx.accounts.employer.key(),
            ctx.accounts.provider.key(),
            OnboardingError::InvalidParameter
        );

        let agreement = &mut ctx.accounts.agreement;
        agreement.employer = ctx.accounts.employer.key();
        agreement.provider = ctx.accounts.provider.key();
        agreement.mint = ctx.accounts.mint.key();
        agreement.vault = ctx.accounts.vault.key();
        agreement.agreement_id = agreement_id;
        agreement.reward_per_onboarding = reward_per_onboarding;
        agreement.max_onboardings = max_onboardings;
        agreement.submission_deadline = submission_deadline;
        agreement.review_period_secs = review_period_secs;
        agreement.terms_hash = terms_hash;
        agreement.pending_count = 0;
        agreement.paid_count = 0;
        agreement.bump = ctx.bumps.agreement;

        emit!(AgreementInitialized {
            agreement: agreement.key(),
            employer: agreement.employer,
            provider: agreement.provider,
            mint: agreement.mint,
            reward_per_onboarding,
            max_onboardings,
            submission_deadline,
            review_period_secs,
            terms_hash,
        });
        Ok(())
    }

    /// Anyone (normally the employer) deposits reward tokens into the vault.
    pub fn fund(ctx: Context<Fund>, amount: u64) -> Result<()> {
        require!(amount > 0, OnboardingError::InvalidParameter);
        token_interface::transfer_checked(
            CpiContext::new(
                ctx.accounts.token_program.key(),
                TransferChecked {
                    from: ctx.accounts.funder_token_account.to_account_info(),
                    mint: ctx.accounts.mint.to_account_info(),
                    to: ctx.accounts.vault.to_account_info(),
                    authority: ctx.accounts.funder.to_account_info(),
                },
            ),
            amount,
            ctx.accounts.mint.decimals,
        )?;
        emit!(Funded {
            agreement: ctx.accounts.agreement.key(),
            funder: ctx.accounts.funder.key(),
            amount,
        });
        Ok(())
    }

    /// Provider reports a completed onboarding. Requires that the employee's
    /// associated token account for the mint exists and that the vault covers
    /// the reward for all pending submissions including this one.
    pub fn submit_onboarding(ctx: Context<SubmitOnboarding>, evidence_hash: [u8; 32]) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;
        let employee = ctx.accounts.employee_wallet.key();
        let agreement = &mut ctx.accounts.agreement;
        require_keys_neq!(employee, agreement.employer, OnboardingError::InvalidEmployee);
        require_keys_neq!(employee, agreement.provider, OnboardingError::InvalidEmployee);
        reserve(agreement, ctx.accounts.vault.amount, now, &evidence_hash)?;

        let onboarding = &mut ctx.accounts.onboarding;
        onboarding.agreement = agreement.key();
        onboarding.employee_wallet = employee;
        onboarding.evidence_hash = evidence_hash;
        onboarding.status = OnboardingStatus::Submitted;
        onboarding.submitted_at = now;
        onboarding.decided_at = 0;
        onboarding.submissions = 1;
        onboarding.reject_reason = 0;
        onboarding.bump = ctx.bumps.onboarding;

        emit!(OnboardingSubmitted {
            agreement: agreement.key(),
            onboarding: onboarding.key(),
            employee_wallet: employee,
            evidence_hash,
            submissions: 1,
        });
        Ok(())
    }

    /// Provider submits again after a rejection (new evidence hash).
    pub fn resubmit_onboarding(ctx: Context<ResubmitOnboarding>, evidence_hash: [u8; 32]) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;
        let agreement = &mut ctx.accounts.agreement;
        let onboarding = &mut ctx.accounts.onboarding;
        require!(
            onboarding.status == OnboardingStatus::Rejected,
            OnboardingError::InvalidStatus
        );
        require!(
            onboarding.submissions < MAX_SUBMISSIONS_PER_EMPLOYEE,
            OnboardingError::TooManySubmissions
        );
        reserve(agreement, ctx.accounts.vault.amount, now, &evidence_hash)?;

        onboarding.evidence_hash = evidence_hash;
        onboarding.status = OnboardingStatus::Submitted;
        onboarding.submitted_at = now;
        onboarding.decided_at = 0;
        onboarding.submissions += 1;
        onboarding.reject_reason = 0;

        emit!(OnboardingSubmitted {
            agreement: agreement.key(),
            onboarding: onboarding.key(),
            employee_wallet: onboarding.employee_wallet,
            evidence_hash,
            submissions: onboarding.submissions,
        });
        Ok(())
    }

    /// Employer confirms the onboarding; the reward is paid to the provider.
    pub fn approve_onboarding(ctx: Context<Settle>) -> Result<()> {
        require_keys_eq!(
            ctx.accounts.authority.key(),
            ctx.accounts.agreement.employer,
            OnboardingError::Unauthorized
        );
        settle(ctx, false)
    }

    /// Provider collects the reward if the employer neither approved nor
    /// rejected within the review period.
    pub fn claim_after_review_period(ctx: Context<Settle>) -> Result<()> {
        require_keys_eq!(
            ctx.accounts.authority.key(),
            ctx.accounts.agreement.provider,
            OnboardingError::Unauthorized
        );
        let now = Clock::get()?.unix_timestamp;
        let review_end = ctx
            .accounts
            .onboarding
            .submitted_at
            .checked_add(ctx.accounts.agreement.review_period_secs)
            .ok_or(OnboardingError::MathOverflow)?;
        require!(now > review_end, OnboardingError::ReviewPeriodNotOver);
        settle(ctx, true)
    }

    /// Employer rejects a submission within the review period.
    /// `reason` is a non-zero code; the explanation is given off-chain.
    pub fn reject_onboarding(ctx: Context<RejectOnboarding>, reason: u8) -> Result<()> {
        require!(reason != 0, OnboardingError::InvalidParameter);
        let now = Clock::get()?.unix_timestamp;
        let agreement = &mut ctx.accounts.agreement;
        let onboarding = &mut ctx.accounts.onboarding;
        require!(
            onboarding.status == OnboardingStatus::Submitted,
            OnboardingError::InvalidStatus
        );
        let review_end = onboarding
            .submitted_at
            .checked_add(agreement.review_period_secs)
            .ok_or(OnboardingError::MathOverflow)?;
        require!(now <= review_end, OnboardingError::ReviewPeriodOver);

        onboarding.status = OnboardingStatus::Rejected;
        onboarding.decided_at = now;
        onboarding.reject_reason = reason;
        agreement.pending_count = agreement
            .pending_count
            .checked_sub(1)
            .ok_or(OnboardingError::MathOverflow)?;

        emit!(OnboardingRejected {
            agreement: agreement.key(),
            onboarding: onboarding.key(),
            employee_wallet: onboarding.employee_wallet,
            reason,
        });
        Ok(())
    }

    /// Employer withdraws tokens that are not reserved for pending submissions.
    pub fn withdraw_unreserved(ctx: Context<WithdrawUnreserved>, amount: u64) -> Result<()> {
        require!(amount > 0, OnboardingError::InvalidParameter);
        let agreement = &ctx.accounts.agreement;
        let reserved = reserved_amount(agreement, agreement.pending_count)?;
        let free = ctx.accounts.vault.amount.saturating_sub(reserved);
        require!(amount <= free, OnboardingError::InsufficientUnreservedFunds);

        transfer_from_vault(
            agreement,
            &ctx.accounts.vault,
            &ctx.accounts.mint,
            &ctx.accounts.employer_token_account,
            &ctx.accounts.token_program,
            amount,
        )?;
        emit!(Withdrawn {
            agreement: agreement.key(),
            amount,
        });
        Ok(())
    }

    /// Employer closes the agreement after the submission deadline once no
    /// submission is pending. Remaining tokens and rent return to the employer.
    pub fn close_agreement(ctx: Context<CloseAgreement>) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;
        let agreement = &ctx.accounts.agreement;
        require!(
            now > agreement.submission_deadline,
            OnboardingError::DeadlineNotReached
        );
        require!(agreement.pending_count == 0, OnboardingError::PendingSubmissions);

        let remaining = ctx.accounts.vault.amount;
        if remaining > 0 {
            transfer_from_vault(
                agreement,
                &ctx.accounts.vault,
                &ctx.accounts.mint,
                &ctx.accounts.employer_token_account,
                &ctx.accounts.token_program,
                remaining,
            )?;
        }

        let id = agreement.agreement_id.to_le_bytes();
        let seeds: &[&[u8]] = &[
            AGREEMENT_SEED,
            agreement.employer.as_ref(),
            agreement.provider.as_ref(),
            &id,
            &[agreement.bump],
        ];
        token_interface::close_account(CpiContext::new_with_signer(
            ctx.accounts.token_program.key(),
            CloseAccount {
                account: ctx.accounts.vault.to_account_info(),
                destination: ctx.accounts.employer.to_account_info(),
                authority: ctx.accounts.agreement.to_account_info(),
            },
            &[seeds],
        ))?;

        emit!(AgreementClosed {
            agreement: agreement.key(),
            returned: remaining,
            paid_count: agreement.paid_count,
        });
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn reserved_amount(agreement: &Agreement, count: u32) -> Result<u64> {
    agreement
        .reward_per_onboarding
        .checked_mul(count as u64)
        .ok_or_else(|| error!(OnboardingError::MathOverflow))
}

/// Common checks for a (re)submission; reserves one reward.
fn reserve(agreement: &mut Agreement, vault_amount: u64, now: i64, evidence_hash: &[u8; 32]) -> Result<()> {
    require!(*evidence_hash != [0u8; 32], OnboardingError::InvalidParameter);
    require!(
        now <= agreement.submission_deadline,
        OnboardingError::DeadlinePassed
    );
    let pending_after = agreement
        .pending_count
        .checked_add(1)
        .ok_or(OnboardingError::MathOverflow)?;
    let committed = agreement
        .paid_count
        .checked_add(pending_after)
        .ok_or(OnboardingError::MathOverflow)?;
    require!(
        committed <= agreement.max_onboardings,
        OnboardingError::MaxOnboardingsReached
    );
    require!(
        vault_amount >= reserved_amount(agreement, pending_after)?,
        OnboardingError::InsufficientVaultFunds
    );
    agreement.pending_count = pending_after;
    Ok(())
}

/// Pays one reward to the provider and marks the onboarding as paid.
fn settle(ctx: Context<Settle>, by_timeout: bool) -> Result<()> {
    let now = Clock::get()?.unix_timestamp;
    require!(
        ctx.accounts.onboarding.status == OnboardingStatus::Submitted,
        OnboardingError::InvalidStatus
    );
    let amount = ctx.accounts.agreement.reward_per_onboarding;

    transfer_from_vault(
        &ctx.accounts.agreement,
        &ctx.accounts.vault,
        &ctx.accounts.mint,
        &ctx.accounts.provider_token_account,
        &ctx.accounts.token_program,
        amount,
    )?;

    let agreement = &mut ctx.accounts.agreement;
    let onboarding = &mut ctx.accounts.onboarding;
    onboarding.status = OnboardingStatus::Paid;
    onboarding.decided_at = now;
    agreement.pending_count = agreement
        .pending_count
        .checked_sub(1)
        .ok_or(OnboardingError::MathOverflow)?;
    agreement.paid_count = agreement
        .paid_count
        .checked_add(1)
        .ok_or(OnboardingError::MathOverflow)?;

    emit!(OnboardingPaid {
        agreement: agreement.key(),
        onboarding: onboarding.key(),
        employee_wallet: onboarding.employee_wallet,
        amount,
        by_timeout,
    });
    Ok(())
}

fn transfer_from_vault<'info>(
    agreement: &Account<'info, Agreement>,
    vault: &InterfaceAccount<'info, TokenAccount>,
    mint: &InterfaceAccount<'info, Mint>,
    to: &InterfaceAccount<'info, TokenAccount>,
    token_program: &Interface<'info, TokenInterface>,
    amount: u64,
) -> Result<()> {
    let id = agreement.agreement_id.to_le_bytes();
    let seeds: &[&[u8]] = &[
        AGREEMENT_SEED,
        agreement.employer.as_ref(),
        agreement.provider.as_ref(),
        &id,
        &[agreement.bump],
    ];
    token_interface::transfer_checked(
        CpiContext::new_with_signer(
            token_program.key(),
            TransferChecked {
                from: vault.to_account_info(),
                mint: mint.to_account_info(),
                to: to.to_account_info(),
                authority: agreement.to_account_info(),
            },
            &[seeds],
        ),
        amount,
        mint.decimals,
    )
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

#[derive(Accounts)]
#[instruction(agreement_id: u64)]
pub struct InitializeAgreement<'info> {
    #[account(mut)]
    pub employer: Signer<'info>,
    /// CHECK: payout authority of the provider; only its address is stored.
    pub provider: UncheckedAccount<'info>,
    pub mint: InterfaceAccount<'info, Mint>,
    #[account(
        init,
        payer = employer,
        space = 8 + Agreement::INIT_SPACE,
        seeds = [AGREEMENT_SEED, employer.key().as_ref(), provider.key().as_ref(), &agreement_id.to_le_bytes()],
        bump
    )]
    pub agreement: Account<'info, Agreement>,
    #[account(
        init,
        payer = employer,
        associated_token::mint = mint,
        associated_token::authority = agreement,
        associated_token::token_program = token_program
    )]
    pub vault: InterfaceAccount<'info, TokenAccount>,
    pub token_program: Interface<'info, TokenInterface>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct Fund<'info> {
    pub funder: Signer<'info>,
    #[account(has_one = mint, has_one = vault)]
    pub agreement: Account<'info, Agreement>,
    pub mint: InterfaceAccount<'info, Mint>,
    #[account(mut)]
    pub vault: InterfaceAccount<'info, TokenAccount>,
    #[account(mut, token::mint = mint, token::authority = funder, token::token_program = token_program)]
    pub funder_token_account: InterfaceAccount<'info, TokenAccount>,
    pub token_program: Interface<'info, TokenInterface>,
}

#[derive(Accounts)]
pub struct SubmitOnboarding<'info> {
    #[account(mut)]
    pub provider: Signer<'info>,
    #[account(mut, has_one = provider @ OnboardingError::Unauthorized, has_one = mint, has_one = vault)]
    pub agreement: Account<'info, Agreement>,
    pub mint: InterfaceAccount<'info, Mint>,
    pub vault: InterfaceAccount<'info, TokenAccount>,
    /// CHECK: wallet of the onboarded employee; only its address is stored.
    pub employee_wallet: UncheckedAccount<'info>,
    /// Proves that the employee wallet can receive the token.
    #[account(
        associated_token::mint = mint,
        associated_token::authority = employee_wallet,
        associated_token::token_program = token_program
    )]
    pub employee_token_account: InterfaceAccount<'info, TokenAccount>,
    #[account(
        init,
        payer = provider,
        space = 8 + Onboarding::INIT_SPACE,
        seeds = [ONBOARDING_SEED, agreement.key().as_ref(), employee_wallet.key().as_ref()],
        bump
    )]
    pub onboarding: Account<'info, Onboarding>,
    pub token_program: Interface<'info, TokenInterface>,
    pub system_program: Program<'info, System>,
}

#[derive(Accounts)]
pub struct ResubmitOnboarding<'info> {
    pub provider: Signer<'info>,
    #[account(mut, has_one = provider @ OnboardingError::Unauthorized, has_one = vault)]
    pub agreement: Account<'info, Agreement>,
    pub vault: InterfaceAccount<'info, TokenAccount>,
    #[account(mut, has_one = agreement)]
    pub onboarding: Account<'info, Onboarding>,
}

/// Used by approve_onboarding (employer) and claim_after_review_period (provider).
#[derive(Accounts)]
pub struct Settle<'info> {
    pub authority: Signer<'info>,
    #[account(mut, has_one = mint, has_one = vault)]
    pub agreement: Account<'info, Agreement>,
    pub mint: InterfaceAccount<'info, Mint>,
    #[account(mut)]
    pub vault: InterfaceAccount<'info, TokenAccount>,
    #[account(mut, has_one = agreement)]
    pub onboarding: Account<'info, Onboarding>,
    #[account(
        mut,
        token::mint = mint,
        token::token_program = token_program,
        constraint = provider_token_account.owner == agreement.provider @ OnboardingError::WrongPayoutAccount
    )]
    pub provider_token_account: InterfaceAccount<'info, TokenAccount>,
    pub token_program: Interface<'info, TokenInterface>,
}

#[derive(Accounts)]
pub struct RejectOnboarding<'info> {
    pub employer: Signer<'info>,
    #[account(mut, has_one = employer @ OnboardingError::Unauthorized)]
    pub agreement: Account<'info, Agreement>,
    #[account(mut, has_one = agreement)]
    pub onboarding: Account<'info, Onboarding>,
}

#[derive(Accounts)]
pub struct WithdrawUnreserved<'info> {
    pub employer: Signer<'info>,
    #[account(has_one = employer @ OnboardingError::Unauthorized, has_one = mint, has_one = vault)]
    pub agreement: Account<'info, Agreement>,
    pub mint: InterfaceAccount<'info, Mint>,
    #[account(mut)]
    pub vault: InterfaceAccount<'info, TokenAccount>,
    #[account(mut, token::mint = mint, token::authority = employer, token::token_program = token_program)]
    pub employer_token_account: InterfaceAccount<'info, TokenAccount>,
    pub token_program: Interface<'info, TokenInterface>,
}

#[derive(Accounts)]
pub struct CloseAgreement<'info> {
    #[account(mut)]
    pub employer: Signer<'info>,
    #[account(
        mut,
        close = employer,
        has_one = employer @ OnboardingError::Unauthorized,
        has_one = mint,
        has_one = vault
    )]
    pub agreement: Account<'info, Agreement>,
    pub mint: InterfaceAccount<'info, Mint>,
    #[account(mut)]
    pub vault: InterfaceAccount<'info, TokenAccount>,
    #[account(mut, token::mint = mint, token::authority = employer, token::token_program = token_program)]
    pub employer_token_account: InterfaceAccount<'info, TokenAccount>,
    pub token_program: Interface<'info, TokenInterface>,
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

#[account]
#[derive(InitSpace)]
pub struct Agreement {
    pub employer: Pubkey,
    pub provider: Pubkey,
    pub mint: Pubkey,
    pub vault: Pubkey,
    pub agreement_id: u64,
    /// Reward in base units of the mint (50 EURC = 50_000_000).
    pub reward_per_onboarding: u64,
    pub max_onboardings: u32,
    /// Unix timestamp; submissions are accepted up to and including it.
    pub submission_deadline: i64,
    pub review_period_secs: i64,
    /// SHA-256 that links this instance to the signed contract terms.
    pub terms_hash: [u8; 32],
    pub pending_count: u32,
    pub paid_count: u32,
    pub bump: u8,
}

#[account]
#[derive(InitSpace)]
pub struct Onboarding {
    pub agreement: Pubkey,
    pub employee_wallet: Pubkey,
    /// SHA-256 of the signed off-chain onboarding declaration.
    pub evidence_hash: [u8; 32],
    pub status: OnboardingStatus,
    pub submitted_at: i64,
    pub decided_at: i64,
    pub submissions: u8,
    pub reject_reason: u8,
    pub bump: u8,
}

#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum OnboardingStatus {
    Submitted,
    Paid,
    Rejected,
}

// ---------------------------------------------------------------------------
// Events and errors
// ---------------------------------------------------------------------------

#[event]
pub struct AgreementInitialized {
    pub agreement: Pubkey,
    pub employer: Pubkey,
    pub provider: Pubkey,
    pub mint: Pubkey,
    pub reward_per_onboarding: u64,
    pub max_onboardings: u32,
    pub submission_deadline: i64,
    pub review_period_secs: i64,
    pub terms_hash: [u8; 32],
}

#[event]
pub struct Funded {
    pub agreement: Pubkey,
    pub funder: Pubkey,
    pub amount: u64,
}

#[event]
pub struct OnboardingSubmitted {
    pub agreement: Pubkey,
    pub onboarding: Pubkey,
    pub employee_wallet: Pubkey,
    pub evidence_hash: [u8; 32],
    pub submissions: u8,
}

#[event]
pub struct OnboardingPaid {
    pub agreement: Pubkey,
    pub onboarding: Pubkey,
    pub employee_wallet: Pubkey,
    pub amount: u64,
    pub by_timeout: bool,
}

#[event]
pub struct OnboardingRejected {
    pub agreement: Pubkey,
    pub onboarding: Pubkey,
    pub employee_wallet: Pubkey,
    pub reason: u8,
}

#[event]
pub struct Withdrawn {
    pub agreement: Pubkey,
    pub amount: u64,
}

#[event]
pub struct AgreementClosed {
    pub agreement: Pubkey,
    pub returned: u64,
    pub paid_count: u32,
}

#[error_code]
pub enum OnboardingError {
    #[msg("Invalid parameter")]
    InvalidParameter,
    #[msg("Signer is not authorized for this action")]
    Unauthorized,
    #[msg("Employee wallet must differ from employer and provider")]
    InvalidEmployee,
    #[msg("Submission deadline has passed")]
    DeadlinePassed,
    #[msg("Submission deadline has not been reached")]
    DeadlineNotReached,
    #[msg("Maximum number of onboardings reached")]
    MaxOnboardingsReached,
    #[msg("Vault does not cover the reward for all pending submissions")]
    InsufficientVaultFunds,
    #[msg("Amount exceeds the unreserved vault balance")]
    InsufficientUnreservedFunds,
    #[msg("Onboarding is not in the required status")]
    InvalidStatus,
    #[msg("Review period is not over yet")]
    ReviewPeriodNotOver,
    #[msg("Review period is over; the submission can no longer be rejected")]
    ReviewPeriodOver,
    #[msg("Too many submissions for this employee wallet")]
    TooManySubmissions,
    #[msg("Submissions are still pending")]
    PendingSubmissions,
    #[msg("Payout account does not belong to the provider")]
    WrongPayoutAccount,
    #[msg("Arithmetic overflow")]
    MathOverflow,
}
