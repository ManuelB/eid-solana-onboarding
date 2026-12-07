//! Integration tests against the compiled program (run `anchor build` first).

use {
    anchor_lang::{
        prelude::Pubkey, solana_program::instruction::Instruction, system_program, AccountDeserialize,
        InstructionData, ToAccountMetas,
    },
    anchor_spl::associated_token::{self, get_associated_token_address},
    eid_onboarding::{Agreement, Onboarding, OnboardingStatus, AGREEMENT_SEED, ONBOARDING_SEED},
    litesvm::LiteSVM,
    solana_account::Account,
    solana_clock::Clock,
    solana_keypair::Keypair,
    solana_message::{Message, VersionedMessage},
    solana_signer::Signer,
    solana_transaction::versioned::VersionedTransaction,
};

const TOKEN_PROGRAM: Pubkey = anchor_spl::token::ID;
const EUR: u64 = 1_000_000;
const REWARD: u64 = 50 * EUR;
const REVIEW: i64 = 14 * 24 * 3600;
const DEADLINE_IN: i64 = 90 * 24 * 3600;
const TERMS_HASH: [u8; 32] = [7u8; 32];

struct Env {
    svm: LiteSVM,
    employer: Keypair,
    provider: Keypair,
    mint: Pubkey,
    agreement: Pubkey,
    vault: Pubkey,
}

fn sol_account(svm: &mut LiteSVM) -> Keypair {
    let kp = Keypair::new();
    svm.airdrop(&kp.pubkey(), 10_000_000_000).unwrap();
    kp
}

fn set_mint(svm: &mut LiteSVM, mint: Pubkey) {
    let mut data = vec![0u8; 82];
    data[44] = 6; // decimals
    data[45] = 1; // is_initialized
    svm.set_account(
        mint,
        Account { lamports: 1_000_000_000, data, owner: TOKEN_PROGRAM, executable: false, rent_epoch: 0 },
    )
    .unwrap();
}

fn set_token_account(svm: &mut LiteSVM, address: Pubkey, mint: Pubkey, owner: Pubkey, amount: u64) {
    let mut data = vec![0u8; 165];
    data[0..32].copy_from_slice(mint.as_ref());
    data[32..64].copy_from_slice(owner.as_ref());
    data[64..72].copy_from_slice(&amount.to_le_bytes());
    data[108] = 1; // AccountState::Initialized
    svm.set_account(
        address,
        Account { lamports: 1_000_000_000, data, owner: TOKEN_PROGRAM, executable: false, rent_epoch: 0 },
    )
    .unwrap();
}

/// Creates the associated token account of `owner` with a balance.
fn give_tokens(svm: &mut LiteSVM, mint: Pubkey, owner: Pubkey, amount: u64) -> Pubkey {
    let ata = get_associated_token_address(&owner, &mint);
    set_token_account(svm, ata, mint, owner, amount);
    ata
}

fn balance(svm: &LiteSVM, token_account: Pubkey) -> u64 {
    let acc = svm.get_account(&token_account).expect("token account");
    u64::from_le_bytes(acc.data[64..72].try_into().unwrap())
}

fn now(svm: &LiteSVM) -> i64 {
    svm.get_sysvar::<Clock>().unix_timestamp
}

fn warp(svm: &mut LiteSVM, secs: i64) {
    let mut clock = svm.get_sysvar::<Clock>();
    clock.unix_timestamp += secs;
    svm.set_sysvar(&clock);
}

fn send(svm: &mut LiteSVM, ix: Instruction, signer: &Keypair) -> Result<(), String> {
    svm.expire_blockhash();
    let msg = Message::new_with_blockhash(&[ix], Some(&signer.pubkey()), &svm.latest_blockhash());
    let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(msg), &[signer]).unwrap();
    svm.send_transaction(tx)
        .map(|_| ())
        .map_err(|e| format!("{:?}\n{}", e.err, e.meta.logs.join("\n")))
}

#[track_caller]
fn expect_err(res: Result<(), String>, needle: &str) {
    match res {
        Ok(()) => panic!("expected error containing {needle:?}, but transaction succeeded"),
        Err(e) => assert!(e.contains(needle), "expected {needle:?} in:\n{e}"),
    }
}

/// For failures raised below Anchor (e.g. by the system program on re-init).
#[track_caller]
fn expect_failure(res: Result<(), String>) {
    assert!(res.is_err(), "transaction unexpectedly succeeded");
}

fn agreement_address(employer: &Pubkey, provider: &Pubkey, id: u64) -> Pubkey {
    Pubkey::find_program_address(
        &[AGREEMENT_SEED, employer.as_ref(), provider.as_ref(), &id.to_le_bytes()],
        &eid_onboarding::id(),
    )
    .0
}

fn onboarding_address(agreement: &Pubkey, employee: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(
        &[ONBOARDING_SEED, agreement.as_ref(), employee.as_ref()],
        &eid_onboarding::id(),
    )
    .0
}

impl Env {
    /// Agreement with the given cap, employer holds 1000 EUR, vault is empty.
    fn new(max_onboardings: u32) -> Env {
        let mut svm = LiteSVM::new();
        svm.add_program(
            eid_onboarding::id(),
            include_bytes!("../../../target/deploy/eid_onboarding.so"),
        )
        .unwrap();
        let mut clock = svm.get_sysvar::<Clock>();
        clock.unix_timestamp = 1_800_000_000;
        svm.set_sysvar(&clock);

        let employer = sol_account(&mut svm);
        let provider = sol_account(&mut svm);
        let mint = Pubkey::new_unique();
        set_mint(&mut svm, mint);
        give_tokens(&mut svm, mint, employer.pubkey(), 1000 * EUR);
        give_tokens(&mut svm, mint, provider.pubkey(), 0);

        let agreement = agreement_address(&employer.pubkey(), &provider.pubkey(), 1);
        let vault = get_associated_token_address(&agreement, &mint);
        let deadline = now(&svm) + DEADLINE_IN;
        let ix = Instruction::new_with_bytes(
            eid_onboarding::id(),
            &eid_onboarding::instruction::InitializeAgreement {
                agreement_id: 1,
                reward_per_onboarding: REWARD,
                max_onboardings,
                submission_deadline: deadline,
                review_period_secs: REVIEW,
                terms_hash: TERMS_HASH,
            }
            .data(),
            eid_onboarding::accounts::InitializeAgreement {
                employer: employer.pubkey(),
                provider: provider.pubkey(),
                mint,
                agreement,
                vault,
                token_program: TOKEN_PROGRAM,
                associated_token_program: associated_token::ID,
                system_program: system_program::ID,
            }
            .to_account_metas(None),
        );
        send(&mut svm, ix, &employer).unwrap();
        Env { svm, employer, provider, mint, agreement, vault }
    }

    fn employer_ata(&self) -> Pubkey {
        get_associated_token_address(&self.employer.pubkey(), &self.mint)
    }

    fn provider_ata(&self) -> Pubkey {
        get_associated_token_address(&self.provider.pubkey(), &self.mint)
    }

    fn agreement_state(&self) -> Agreement {
        let acc = self.svm.get_account(&self.agreement).expect("agreement");
        Agreement::try_deserialize(&mut &acc.data[..]).unwrap()
    }

    fn onboarding_state(&self, employee: &Pubkey) -> Onboarding {
        let acc = self.svm.get_account(&onboarding_address(&self.agreement, employee)).expect("onboarding");
        Onboarding::try_deserialize(&mut &acc.data[..]).unwrap()
    }

    /// New employee wallet with an (empty) token account.
    fn employee(&mut self) -> Pubkey {
        let wallet = Pubkey::new_unique();
        give_tokens(&mut self.svm, self.mint, wallet, 0);
        wallet
    }

    fn fund(&mut self, amount: u64) -> Result<(), String> {
        let ix = Instruction::new_with_bytes(
            eid_onboarding::id(),
            &eid_onboarding::instruction::Fund { amount }.data(),
            eid_onboarding::accounts::Fund {
                funder: self.employer.pubkey(),
                agreement: self.agreement,
                mint: self.mint,
                vault: self.vault,
                funder_token_account: self.employer_ata(),
                token_program: TOKEN_PROGRAM,
            }
            .to_account_metas(None),
        );
        send(&mut self.svm, ix, &self.employer)
    }

    fn submit_as(&mut self, signer: &Keypair, employee: Pubkey, hash: [u8; 32]) -> Result<(), String> {
        let ix = Instruction::new_with_bytes(
            eid_onboarding::id(),
            &eid_onboarding::instruction::SubmitOnboarding { evidence_hash: hash }.data(),
            eid_onboarding::accounts::SubmitOnboarding {
                provider: signer.pubkey(),
                agreement: self.agreement,
                mint: self.mint,
                vault: self.vault,
                employee_wallet: employee,
                employee_token_account: get_associated_token_address(&employee, &self.mint),
                onboarding: onboarding_address(&self.agreement, &employee),
                token_program: TOKEN_PROGRAM,
                system_program: system_program::ID,
            }
            .to_account_metas(None),
        );
        send(&mut self.svm, ix, signer)
    }

    fn submit(&mut self, employee: Pubkey) -> Result<(), String> {
        let provider = self.provider.insecure_clone();
        self.submit_as(&provider, employee, [1u8; 32])
    }

    fn resubmit(&mut self, employee: Pubkey) -> Result<(), String> {
        let ix = Instruction::new_with_bytes(
            eid_onboarding::id(),
            &eid_onboarding::instruction::ResubmitOnboarding { evidence_hash: [2u8; 32] }.data(),
            eid_onboarding::accounts::ResubmitOnboarding {
                provider: self.provider.pubkey(),
                agreement: self.agreement,
                vault: self.vault,
                onboarding: onboarding_address(&self.agreement, &employee),
            }
            .to_account_metas(None),
        );
        send(&mut self.svm, ix, &self.provider)
    }

    fn settle_accounts(&self, authority: Pubkey, employee: Pubkey, payout: Pubkey) -> Vec<anchor_lang::prelude::AccountMeta> {
        eid_onboarding::accounts::Settle {
            authority,
            agreement: self.agreement,
            mint: self.mint,
            vault: self.vault,
            onboarding: onboarding_address(&self.agreement, &employee),
            provider_token_account: payout,
            token_program: TOKEN_PROGRAM,
        }
        .to_account_metas(None)
    }

    fn approve_as(&mut self, signer: &Keypair, employee: Pubkey, payout: Pubkey) -> Result<(), String> {
        let ix = Instruction::new_with_bytes(
            eid_onboarding::id(),
            &eid_onboarding::instruction::ApproveOnboarding {}.data(),
            self.settle_accounts(signer.pubkey(), employee, payout),
        );
        send(&mut self.svm, ix, signer)
    }

    fn approve(&mut self, employee: Pubkey) -> Result<(), String> {
        let employer = self.employer.insecure_clone();
        let payout = self.provider_ata();
        self.approve_as(&employer, employee, payout)
    }

    fn claim_as(&mut self, signer: &Keypair, employee: Pubkey) -> Result<(), String> {
        let ix = Instruction::new_with_bytes(
            eid_onboarding::id(),
            &eid_onboarding::instruction::ClaimAfterReviewPeriod {}.data(),
            self.settle_accounts(signer.pubkey(), employee, self.provider_ata()),
        );
        send(&mut self.svm, ix, signer)
    }

    fn claim(&mut self, employee: Pubkey) -> Result<(), String> {
        let provider = self.provider.insecure_clone();
        self.claim_as(&provider, employee)
    }

    fn reject_as(&mut self, signer: &Keypair, employee: Pubkey, reason: u8) -> Result<(), String> {
        let ix = Instruction::new_with_bytes(
            eid_onboarding::id(),
            &eid_onboarding::instruction::RejectOnboarding { reason }.data(),
            eid_onboarding::accounts::RejectOnboarding {
                employer: signer.pubkey(),
                agreement: self.agreement,
                onboarding: onboarding_address(&self.agreement, &employee),
            }
            .to_account_metas(None),
        );
        send(&mut self.svm, ix, signer)
    }

    fn reject(&mut self, employee: Pubkey) -> Result<(), String> {
        let employer = self.employer.insecure_clone();
        self.reject_as(&employer, employee, 1)
    }

    fn withdraw_as(&mut self, signer: &Keypair, amount: u64) -> Result<(), String> {
        let ix = Instruction::new_with_bytes(
            eid_onboarding::id(),
            &eid_onboarding::instruction::WithdrawUnreserved { amount }.data(),
            eid_onboarding::accounts::WithdrawUnreserved {
                employer: signer.pubkey(),
                agreement: self.agreement,
                mint: self.mint,
                vault: self.vault,
                employer_token_account: get_associated_token_address(&signer.pubkey(), &self.mint),
                token_program: TOKEN_PROGRAM,
            }
            .to_account_metas(None),
        );
        send(&mut self.svm, ix, signer)
    }

    fn withdraw(&mut self, amount: u64) -> Result<(), String> {
        let employer = self.employer.insecure_clone();
        self.withdraw_as(&employer, amount)
    }

    fn close(&mut self) -> Result<(), String> {
        let ix = Instruction::new_with_bytes(
            eid_onboarding::id(),
            &eid_onboarding::instruction::CloseAgreement {}.data(),
            eid_onboarding::accounts::CloseAgreement {
                employer: self.employer.pubkey(),
                agreement: self.agreement,
                mint: self.mint,
                vault: self.vault,
                employer_token_account: self.employer_ata(),
                token_program: TOKEN_PROGRAM,
            }
            .to_account_metas(None),
        );
        send(&mut self.svm, ix, &self.employer)
    }
}

#[test]
fn initialize_stores_parameters() {
    let env = Env::new(10);
    let a = env.agreement_state();
    assert_eq!(a.employer, env.employer.pubkey());
    assert_eq!(a.provider, env.provider.pubkey());
    assert_eq!(a.mint, env.mint);
    assert_eq!(a.vault, env.vault);
    assert_eq!(a.reward_per_onboarding, REWARD);
    assert_eq!(a.max_onboardings, 10);
    assert_eq!(a.review_period_secs, REVIEW);
    assert_eq!(a.terms_hash, TERMS_HASH);
    assert_eq!((a.pending_count, a.paid_count), (0, 0));
    assert_eq!(balance(&env.svm, env.vault), 0);
}

#[test]
fn approve_pays_fifty_eurc_to_provider() {
    let mut env = Env::new(10);
    env.fund(100 * EUR).unwrap();
    let employee = env.employee();
    env.submit(employee).unwrap();
    assert_eq!(env.agreement_state().pending_count, 1);
    assert_eq!(env.onboarding_state(&employee).status, OnboardingStatus::Submitted);

    env.approve(employee).unwrap();
    assert_eq!(balance(&env.svm, env.provider_ata()), 50 * EUR);
    assert_eq!(balance(&env.svm, env.vault), 50 * EUR);
    assert_eq!(balance(&env.svm, env.employer_ata()), 900 * EUR);
    let a = env.agreement_state();
    assert_eq!((a.pending_count, a.paid_count), (0, 1));
    let o = env.onboarding_state(&employee);
    assert_eq!(o.status, OnboardingStatus::Paid);
    assert_eq!(o.employee_wallet, employee);
    assert_eq!(o.evidence_hash, [1u8; 32]);

    // No second payout for the same onboarding, neither way.
    expect_err(env.approve(employee), "InvalidStatus");
    warp(&mut env.svm, REVIEW + 1);
    expect_err(env.claim(employee), "InvalidStatus");
    assert_eq!(balance(&env.svm, env.provider_ata()), 50 * EUR);
}

#[test]
fn same_employee_cannot_be_submitted_twice() {
    let mut env = Env::new(10);
    env.fund(200 * EUR).unwrap();
    let employee = env.employee();
    env.submit(employee).unwrap();
    expect_failure(env.submit(employee));
    assert_eq!(env.agreement_state().pending_count, 1);
    env.approve(employee).unwrap();
    expect_failure(env.submit(employee));
    expect_err(env.resubmit(employee), "InvalidStatus");
    let a = env.agreement_state();
    assert_eq!((a.pending_count, a.paid_count), (0, 1));
    assert_eq!(balance(&env.svm, env.provider_ata()), 50 * EUR);
}

#[test]
fn rejected_onboarding_is_never_paid() {
    let mut env = Env::new(10);
    env.fund(50 * EUR).unwrap();
    let employee = env.employee();
    env.submit(employee).unwrap();
    env.reject(employee).unwrap();
    expect_err(env.approve(employee), "InvalidStatus");
    warp(&mut env.svm, REVIEW + 1);
    expect_err(env.claim(employee), "InvalidStatus");
    expect_err(env.approve(employee), "InvalidStatus");
    assert_eq!(balance(&env.svm, env.provider_ata()), 0);
    env.withdraw(50 * EUR).unwrap();
}

#[test]
fn submission_needs_vault_cover_and_reserves_it() {
    let mut env = Env::new(10);
    let first = env.employee();
    let second = env.employee();
    expect_err(env.submit(first), "InsufficientVaultFunds");

    env.fund(60 * EUR).unwrap();
    env.submit(first).unwrap();
    expect_err(env.submit(second), "InsufficientVaultFunds");

    // 50 are reserved, only 10 are free.
    expect_err(env.withdraw(11 * EUR), "InsufficientUnreservedFunds");
    env.withdraw(10 * EUR).unwrap();
    expect_err(env.withdraw(1), "InsufficientUnreservedFunds");
    assert_eq!(balance(&env.svm, env.vault), 50 * EUR);

    // The reserved reward is still paid.
    env.approve(first).unwrap();
    assert_eq!(balance(&env.svm, env.provider_ata()), 50 * EUR);
    assert_eq!(balance(&env.svm, env.vault), 0);
}

#[test]
fn reject_releases_reservation_and_limits_resubmissions() {
    let mut env = Env::new(10);
    env.fund(50 * EUR).unwrap();
    let employee = env.employee();
    env.submit(employee).unwrap();
    expect_err(env.resubmit(employee), "InvalidStatus");

    env.reject(employee).unwrap();
    let o = env.onboarding_state(&employee);
    assert_eq!((o.status, o.reject_reason, o.submissions), (OnboardingStatus::Rejected, 1, 1));
    assert_eq!(env.agreement_state().pending_count, 0);
    expect_err(env.approve(employee), "InvalidStatus");
    expect_err(env.reject(employee), "InvalidStatus");

    // Released funds can leave; a resubmission then needs new cover.
    env.withdraw(50 * EUR).unwrap();
    expect_err(env.resubmit(employee), "InsufficientVaultFunds");
    env.fund(50 * EUR).unwrap();

    env.resubmit(employee).unwrap();
    let o = env.onboarding_state(&employee);
    assert_eq!((o.status, o.submissions, o.evidence_hash), (OnboardingStatus::Submitted, 2, [2u8; 32]));
    env.reject(employee).unwrap();
    env.resubmit(employee).unwrap();
    env.reject(employee).unwrap();
    expect_err(env.resubmit(employee), "TooManySubmissions");
    assert_eq!(balance(&env.svm, env.provider_ata()), 0);
}

#[test]
fn resubmission_can_be_approved() {
    let mut env = Env::new(10);
    env.fund(50 * EUR).unwrap();
    let employee = env.employee();
    env.submit(employee).unwrap();
    env.reject(employee).unwrap();
    env.resubmit(employee).unwrap();
    env.approve(employee).unwrap();
    assert_eq!(balance(&env.svm, env.provider_ata()), 50 * EUR);
    assert_eq!(env.agreement_state().paid_count, 1);
}

#[test]
fn provider_can_claim_only_after_review_period() {
    let mut env = Env::new(10);
    env.fund(50 * EUR).unwrap();
    let employee = env.employee();
    env.submit(employee).unwrap();

    expect_err(env.claim(employee), "ReviewPeriodNotOver");
    warp(&mut env.svm, REVIEW); // exactly at the end: still the employer's turn
    expect_err(env.claim(employee), "ReviewPeriodNotOver");
    warp(&mut env.svm, 1);

    expect_err(env.reject(employee), "ReviewPeriodOver");
    env.claim(employee).unwrap();
    assert_eq!(balance(&env.svm, env.provider_ata()), 50 * EUR);
    assert_eq!(env.onboarding_state(&employee).status, OnboardingStatus::Paid);
    expect_err(env.claim(employee), "InvalidStatus");
}

#[test]
fn employer_can_reject_until_end_of_review_period() {
    let mut env = Env::new(10);
    env.fund(50 * EUR).unwrap();
    let employee = env.employee();
    env.submit(employee).unwrap();
    warp(&mut env.svm, REVIEW);
    env.reject(employee).unwrap();
    assert_eq!(env.onboarding_state(&employee).status, OnboardingStatus::Rejected);
}

#[test]
fn roles_are_enforced() {
    let mut env = Env::new(10);
    env.fund(100 * EUR).unwrap();
    let employee = env.employee();
    let stranger = sol_account(&mut env.svm);
    give_tokens(&mut env.svm, env.mint, stranger.pubkey(), 0);
    let employer = env.employer.insecure_clone();
    let provider = env.provider.insecure_clone();

    // Only the provider submits.
    expect_err(env.submit_as(&stranger, employee, [1u8; 32]), "Unauthorized");
    expect_err(env.submit_as(&employer, employee, [1u8; 32]), "Unauthorized");
    env.submit(employee).unwrap();

    // Only the employer approves or rejects.
    let payout = env.provider_ata();
    expect_err(env.approve_as(&provider, employee, payout), "Unauthorized");
    expect_err(env.approve_as(&stranger, employee, payout), "Unauthorized");
    expect_err(env.reject_as(&provider, employee, 1), "Unauthorized");
    expect_err(env.reject_as(&stranger, employee, 1), "Unauthorized");

    // Only the provider claims after the review period.
    warp(&mut env.svm, REVIEW + 1);
    expect_err(env.claim_as(&employer, employee), "Unauthorized");
    expect_err(env.claim_as(&stranger, employee), "Unauthorized");

    // Only the employer withdraws.
    expect_err(env.withdraw_as(&provider, EUR), "Unauthorized");
    expect_err(env.withdraw_as(&stranger, EUR), "Unauthorized");
    assert_eq!(balance(&env.svm, env.vault), 100 * EUR);
}

#[test]
fn payout_goes_only_to_the_provider() {
    let mut env = Env::new(10);
    env.fund(50 * EUR).unwrap();
    let employee = env.employee();
    env.submit(employee).unwrap();
    let employer = env.employer.insecure_clone();

    // Employer cannot redirect the reward to an own or foreign account.
    let own = env.employer_ata();
    expect_err(env.approve_as(&employer, employee, own), "WrongPayoutAccount");
    let other = give_tokens(&mut env.svm, env.mint, Pubkey::new_unique(), 0);
    expect_err(env.approve_as(&employer, employee, other), "WrongPayoutAccount");
    assert_eq!(balance(&env.svm, env.vault), 50 * EUR);
}

#[test]
fn invalid_submissions_are_refused() {
    let mut env = Env::new(10);
    env.fund(100 * EUR).unwrap();
    let provider = env.provider.insecure_clone();

    // Employee wallet without a token account for the mint.
    let no_wallet = Pubkey::new_unique();
    expect_err(env.submit(no_wallet), "AccountNotInitialized");

    // Evidence hash must be set.
    let employee = env.employee();
    expect_err(env.submit_as(&provider, employee, [0u8; 32]), "InvalidParameter");

    // Employer and provider cannot be the onboarded employee.
    expect_err(env.submit(env.provider.pubkey()), "InvalidEmployee");
    expect_err(env.submit(env.employer.pubkey()), "InvalidEmployee");

    // Reject needs a reason code.
    env.submit(employee).unwrap();
    let employer = env.employer.insecure_clone();
    expect_err(env.reject_as(&employer, employee, 0), "InvalidParameter");
}

#[test]
fn cap_counts_paid_and_pending() {
    let mut env = Env::new(2);
    env.fund(500 * EUR).unwrap();
    let (a, b, c) = (env.employee(), env.employee(), env.employee());
    env.submit(a).unwrap();
    env.submit(b).unwrap();
    expect_err(env.submit(c), "MaxOnboardingsReached");
    env.approve(a).unwrap();
    expect_err(env.submit(c), "MaxOnboardingsReached");
    // A rejection frees a slot again.
    env.reject(b).unwrap();
    env.submit(c).unwrap();
    expect_err(env.resubmit(b), "MaxOnboardingsReached");
    env.approve(c).unwrap();
    assert_eq!(balance(&env.svm, env.provider_ata()), 100 * EUR);
    assert_eq!(env.agreement_state().paid_count, 2);
}

#[test]
fn deadline_and_close() {
    let mut env = Env::new(10);
    env.fund(120 * EUR).unwrap();
    let (a, b, late) = (env.employee(), env.employee(), env.employee());
    env.submit(a).unwrap();
    env.approve(a).unwrap();
    expect_err(env.close(), "DeadlineNotReached");

    // Submitted exactly at the deadline is still in time.
    warp(&mut env.svm, DEADLINE_IN);
    env.submit(b).unwrap();
    warp(&mut env.svm, 1);
    expect_err(env.submit(late), "DeadlinePassed");

    // A pending submission blocks closing and stays payable after the deadline.
    expect_err(env.close(), "PendingSubmissions");
    env.reject(b).unwrap();
    expect_err(env.resubmit(b), "DeadlinePassed");

    env.close().unwrap();
    assert_eq!(balance(&env.svm, env.provider_ata()), 50 * EUR);
    assert_eq!(balance(&env.svm, env.employer_ata()), 950 * EUR);
    let gone = |pk: &Pubkey| env.svm.get_account(pk).map_or(true, |a| a.lamports == 0);
    assert!(gone(&env.vault));
    assert!(gone(&env.agreement));
}

#[test]
fn pending_submission_is_paid_after_deadline() {
    let mut env = Env::new(10);
    env.fund(50 * EUR).unwrap();
    let employee = env.employee();
    env.submit(employee).unwrap();
    warp(&mut env.svm, DEADLINE_IN + 1);
    expect_err(env.close(), "PendingSubmissions");
    expect_err(env.withdraw(1), "InsufficientUnreservedFunds");
    warp(&mut env.svm, REVIEW);
    env.claim(employee).unwrap();
    assert_eq!(balance(&env.svm, env.provider_ata()), 50 * EUR);
    env.close().unwrap();
}

#[test]
fn initialize_rejects_bad_parameters() {
    let mut svm = LiteSVM::new();
    svm.add_program(
        eid_onboarding::id(),
        include_bytes!("../../../target/deploy/eid_onboarding.so"),
    )
    .unwrap();
    let employer = sol_account(&mut svm);
    let provider = Pubkey::new_unique();
    let mint = Pubkey::new_unique();
    set_mint(&mut svm, mint);
    let t = now(&svm);

    let mut try_init = |id: u64, provider: Pubkey, reward: u64, max: u32, deadline: i64, review: i64| {
        let agreement = agreement_address(&employer.pubkey(), &provider, id);
        let ix = Instruction::new_with_bytes(
            eid_onboarding::id(),
            &eid_onboarding::instruction::InitializeAgreement {
                agreement_id: id,
                reward_per_onboarding: reward,
                max_onboardings: max,
                submission_deadline: deadline,
                review_period_secs: review,
                terms_hash: TERMS_HASH,
            }
            .data(),
            eid_onboarding::accounts::InitializeAgreement {
                employer: employer.pubkey(),
                provider,
                mint,
                agreement,
                vault: get_associated_token_address(&agreement, &mint),
                token_program: TOKEN_PROGRAM,
                associated_token_program: associated_token::ID,
                system_program: system_program::ID,
            }
            .to_account_metas(None),
        );
        send(&mut svm, ix, &employer)
    };

    expect_err(try_init(1, provider, 0, 10, t + 100, REVIEW), "InvalidParameter");
    expect_err(try_init(1, provider, REWARD, 0, t + 100, REVIEW), "InvalidParameter");
    expect_err(try_init(1, provider, REWARD, 10, t, REVIEW), "InvalidParameter");
    expect_err(try_init(1, provider, REWARD, 10, t + 100, 0), "InvalidParameter");
    expect_err(try_init(1, employer.pubkey(), REWARD, 10, t + 100, REVIEW), "InvalidParameter");
    try_init(1, provider, REWARD, 10, t + 100, REVIEW).unwrap();
    // Same id for the same pair cannot be initialized twice; a new id can.
    expect_failure(try_init(1, provider, 1, 99, t + 999, 1));
    try_init(2, provider, REWARD, 10, t + 100, REVIEW).unwrap();
}
