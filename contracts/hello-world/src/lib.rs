#![no_std]

use soroban_sdk::{
    contract, contractimpl, contracttype, token::TokenClient, Address, Env, IntoVal,
    Symbol, Vec, panic_with_error, Map, String,
};

// ========== ĐỊNH NGHĨA KIỂU DỮ LIỆU ==========

#[contracttype]
pub enum DataKey {
    Escrow(u64),           // Lưu thông tin escrow theo ID
    NextId,                // ID tiếp theo
    UserEscrows(Address),  // Danh sách escrow của user
}

#[contracttype]
#[derive(Clone)]
pub enum EscrowStatus {
    Active,           // Đang hoạt động - vốn đang sinh lời
    PartiallyPaid,    // Đã giải ngân một phần
    Completed,        // Hoàn thành - đã giải ngân hết
    Disputed,         // Đang tranh chấp
    Cancelled,        // Đã hủy
    Refunded,         // Đã hoàn tiền
}

#[contracttype]
#[derive(Clone)]
pub struct Milestone {
    pub id: u32,                    // ID milestone
    pub description: String,        // Mô tả milestone (có thể là hash của file off-chain)
    pub percentage: u32,            // Phần trăm giải ngân (basis points: 10000 = 100%)
    pub is_completed: bool,         // Đã hoàn thành chưa
    pub completed_at: Option<u64>,  // Thời gian hoàn thành
}

#[contracttype]
#[derive(Clone)]
pub struct YieldDistribution {
    pub last_distribution_time: u64,    // Lần cuối phân phối yield
    pub accumulated_yield: i128,        // Yield đã tích lũy chưa phân phối
    pub total_yield_distributed: i128,  // Tổng yield đã phân phối
}

#[contracttype]
#[derive(Clone)]
pub struct EscrowInfo {
    pub id: u64,
    pub buyer: Address,           // Người mua (bên đặt cọc)
    pub seller: Address,          // Người bán (bên nhận tiền)
    pub arbitrator: Option<Address>,
    
    // Token information
    pub deposit_token: Address,   // Token dùng để ký quỹ (USDC, XLM...)
    pub yield_token: Option<Address>, // Token sinh lời (tokenized MMF, staking derivative)
    
    // Financial data
    pub total_amount: i128,        // Tổng số tiền ký quỹ ban đầu
    pub remaining_amount: i128,    // Số tiền còn lại trong escrow
    pub disbursed_amount: i128,    // Số tiền đã giải ngân
    
    // Milestones
    pub milestones: Vec<Milestone>, // Danh sách các milestone
    pub current_milestone: u32,    // Milestone hiện tại đang xử lý
    
    // Yield management
    pub yield_distribution: YieldDistribution,
    pub yield_rate_bps: u32,       // Lãi suất sinh lời (basis points: 100 = 1%)
    
    // Status & time
    pub status: EscrowStatus,
    pub expiry_time: u64,          // Thời gian hết hạn (timestamp)
    pub created_at: u64,
    pub completed_at: Option<u64>,
}

#[contracterror]
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum EscrowError {
    NotAuthorized = 1,
    InvalidAmount = 2,
    AlreadyCompleted = 3,
    AlreadyCancelled = 4,
    Expired = 5,
    NotFound = 6,
    InvalidStatus = 7,
    InsufficientBalance = 8,
    TransferFailed = 9,
    MilestoneNotFound = 10,
    MilestoneAlreadyCompleted = 11,
    InvalidPercentage = 12,
    TotalPercentageExceeded = 13,
    NoYieldToken = 14,
    YieldCalculationFailed = 15,
}

// ========== MAIN CONTRACT ==========

#[contract]
pub struct SmartYieldEscrow;

#[contractimpl]
impl SmartYieldEscrow {
    
    // ========== KHỞI TẠO ==========
    
    pub fn initialize(env: Env) {
        env.storage().instance().set(&DataKey::NextId, &1u64);
    }
    
    // ========== TẠO ESCROW VỚI YIELD-ENABLED ==========
    
    /// Tạo escrow mới với khả năng sinh lời cho vốn ký quỹ
    /// yield_token: token sinh lời (ví dụ: tokenized money market fund)
    /// yield_rate_bps: lãi suất dự kiến (basis points, ví dụ: 500 = 5%)
    pub fn create_yield_escrow(
        env: Env,
        buyer: Address,
        seller: Address,
        deposit_token: Address,
        yield_token: Option<Address>,
        amount: i128,
        yield_rate_bps: u32,
        expiry_time: u64,
        arbitrator: Option<Address>,
    ) -> u64 {
        buyer.require_auth();
        
        if amount <= 0 {
            panic_with_error!(&env, EscrowError::InvalidAmount);
        }
        
        let next_id: u64 = env
            .storage()
            .instance()
            .get(&DataKey::NextId)
            .unwrap_or(1u64);
        
        let now = env.ledger().timestamp();
        
        // Tạo escrow info
        let escrow = EscrowInfo {
            id: next_id,
            buyer: buyer.clone(),
            seller: seller.clone(),
            arbitrator,
            deposit_token: deposit_token.clone(),
            yield_token: yield_token.clone(),
            total_amount: amount,
            remaining_amount: amount,
            disbursed_amount: 0,
            milestones: Vec::new(&env),
            current_milestone: 0,
            yield_distribution: YieldDistribution {
                last_distribution_time: now,
                accumulated_yield: 0,
                total_yield_distributed: 0,
            },
            yield_rate_bps,
            status: EscrowStatus::Active,
            expiry_time,
            created_at: now,
            completed_at: None,
        };
        
        // Chuyển token từ buyer vào contract
        let token_client = TokenClient::new(&env, &deposit_token);
        
        // Nếu có yield_token, chuyển deposit_token thành yield_token (simulate)
        // Trong thực tế, bạn sẽ cần swap hoặc deposit vào yield pool
        if let Some(yield_token_addr) = &yield_token {
            // Transfer deposit token to contract
            token_client.transfer(&buyer, &env.current_contract_address(), &amount);
            
            // TODO: Convert deposit token to yield-bearing token
            // Ví dụ: deposit USDC into money market fund, receive yUSDC
            // Ở đây mình giả định đã có yield token được mint
            let yield_client = TokenClient::new(&env, yield_token_addr);
            
            // Log rằng cần thực hiện conversion off-chain hoặc qua swap
            env.events().publish(
                (Symbol::new(&env, "yield_conversion_needed"), next_id),
                (deposit_token, yield_token_addr, amount),
            );
        } else {
            // Không sinh lời, chỉ giữ token thường
            token_client.transfer(&buyer, &env.current_contract_address(), &amount);
        }
        
        // Lưu escrow
        env.storage().instance().set(&DataKey::Escrow(next_id), &escrow);
        
        // Lưu vào danh sách của user
        let mut user_escrows = Self::get_user_escrows(&env, &buyer);
        user_escrows.push_back(next_id);
        env.storage().instance().set(&DataKey::UserEscrows(buyer), &user_escrows);
        
        // Tăng ID
        env.storage().instance().set(&DataKey::NextId, &(next_id + 1));
        
        // Event
        env.events().publish(
            (Symbol::new(&env, "yield_escrow_created"), next_id),
            (buyer, seller, amount, yield_rate_bps),
        );
        
        next_id
    }
    
    // ========== THÊM MILESTONE ==========
    
    pub fn add_milestones(
        env: Env,
        escrow_id: u64,
        seller: Address,
        milestone_descriptions: Vec<String>,
        milestone_percentages: Vec<u32>,
    ) {
        seller.require_auth();
        
        let mut escrow = Self::get_escrow_internal(&env, escrow_id);
        
        if escrow.seller != seller {
            panic_with_error!(&env, EscrowError::NotAuthorized);
        }
        
        if escrow.status != EscrowStatus::Active {
            panic_with_error!(&env, EscrowError::InvalidStatus);
        }
        
        // Kiểm tra tổng percentage = 100%
        let mut total_pct = 0u32;
        for pct in milestone_percentages.iter() {
            total_pct += pct;
        }
        
        if total_pct != 10000 { // 100% = 10000 basis points
            panic_with_error!(&env, EscrowError::TotalPercentageExceeded);
        }
        
        // Thêm milestones
        let mut new_milestones = Vec::new(&env);
        for i in 0..milestone_descriptions.len() {
            let milestone = Milestone {
                id: i as u32,
                description: milestone_descriptions.get(i).unwrap().clone(),
                percentage: milestone_percentages.get(i).unwrap(),
                is_completed: false,
                completed_at: None,
            };
            new_milestones.push_back(milestone);
        }
        
        escrow.milestones = new_milestones;
        env.storage().instance().set(&DataKey::Escrow(escrow_id), &escrow);
        
        env.events().publish(
            (Symbol::new(&env, "milestones_added"), escrow_id),
            (seller, milestone_descriptions.len() as u32),
        );
    }
    
    // ========== GIẢI NGÂN THEO MILESTONE (LINH HOẠT) ==========
    
    /// Giải ngân cho milestone hiện tại
    pub fn disburse_milestone(
        env: Env,
        escrow_id: u64,
        buyer: Address,
        milestone_id: u32,
    ) -> i128 {
        buyer.require_auth();
        
        let mut escrow = Self::get_escrow_internal(&env, escrow_id);
        
        if escrow.buyer != buyer {
            panic_with_error!(&env, EscrowError::NotAuthorized);
        }
        
        if escrow.status != EscrowStatus::Active && escrow.status != EscrowStatus::PartiallyPaid {
            panic_with_error!(&env, EscrowError::InvalidStatus);
        }
        
        // Tìm milestone
        let mut milestone_found = false;
        let mut milestone_amount = 0i128;
        
        for i in 0..escrow.milestones.len() {
            let mut milestone = escrow.milestones.get(i).unwrap();
            if milestone.id == milestone_id && !milestone.is_completed {
                milestone_found = true;
                milestone_amount = (escrow.total_amount * milestone.percentage as i128) / 10000;
                
                // Đánh dấu hoàn thành
                milestone.is_completed = true;
                milestone.completed_at = Some(env.ledger().timestamp());
                escrow.milestones.set(i, milestone);
                break;
            }
        }
        
        if !milestone_found {
            panic_with_error!(&env, EscrowError::MilestoneNotFound);
        }
        
        // Tính yield đã sinh ra trước khi giải ngân
        let yield_earned = Self::calculate_and_distribute_yield(&env, &mut escrow);
        
        // Giải ngân
        let disbursed_amount = Self::disburse_funds(&env, &mut escrow, milestone_amount);
        
        // Cập nhật trạng thái
        escrow.disbursed_amount += disbursed_amount;
        escrow.remaining_amount -= disbursed_amount;
        
        // Kiểm tra xem đã hoàn thành tất cả milestones chưa
        let mut all_completed = true;
        for i in 0..escrow.milestones.len() {
            let milestone = escrow.milestones.get(i).unwrap();
            if !milestone.is_completed {
                all_completed = false;
                break;
            }
        }
        
        if all_completed {
            escrow.status = EscrowStatus::Completed;
            escrow.completed_at = Some(env.ledger().timestamp());
        } else {
            escrow.status = EscrowStatus::PartiallyPaid;
        }
        
        // Lưu lại
        env.storage().instance().set(&DataKey::Escrow(escrow_id), &escrow);
        
        // Event
        env.events().publish(
            (Symbol::new(&env, "milestone_disbursed"), escrow_id),
            (milestone_id, disbursed_amount, yield_earned),
        );
        
        disbursed_amount
    }
    
    // ========== TỰ ĐỘNG GIẢI NGÂN (KHI CÓ XÁC NHẬN TỪ ORACLE) ==========
    
    /// Giải ngân tự động khi điều kiện được đáp ứng (gọi từ oracle hoặc webhook)
    pub fn auto_disburse(
        env: Env,
        escrow_id: u64,
        milestone_id: u32,
        verifier: Address,
        proof: String,
    ) -> i128 {
        // verifier có thể là oracle address hoặc multi-sig
        verifier.require_auth();
        
        let mut escrow = Self::get_escrow_internal(&env, escrow_id);
        
        // Kiểm tra verifier có được ủy quyền không
        // Trong thực tế, bạn nên có whitelist verifiers
        let is_authorized = match &escrow.arbitrator {
            Some(arb) => arb == verifier,
            None => false,
        };
        
        if !is_authorized {
            panic_with_error!(&env, EscrowError::NotAuthorized);
        }
        
        // Verify proof (có thể là hash của document, signature từ logistics provider...)
        env.events().publish(
            (Symbol::new(&env, "auto_disburse_triggered"), escrow_id),
            (milestone_id, proof),
        );
        
        // Gọi hàm giải ngân với buyer là người xác nhận? Không, auto thì buyer không cần
        // Tuy nhiên cần đảm bảo milestone chưa được hoàn thành
        
        // ... logic tương tự disburse_milestone nhưng không cần buyer auth
        
        let yield_earned = Self::calculate_and_distribute_yield(&env, &mut escrow);
        
        // Tìm và xác nhận milestone
        let mut milestone_amount = 0i128;
        for i in 0..escrow.milestones.len() {
            let mut milestone = escrow.milestones.get(i).unwrap();
            if milestone.id == milestone_id && !milestone.is_completed {
                milestone_amount = (escrow.total_amount * milestone.percentage as i128) / 10000;
                milestone.is_completed = true;
                milestone.completed_at = Some(env.ledger().timestamp());
                escrow.milestones.set(i, milestone);
                break;
            }
        }
        
        let disbursed_amount = Self::disburse_funds(&env, &mut escrow, milestone_amount);
        escrow.disbursed_amount += disbursed_amount;
        escrow.remaining_amount -= disbursed_amount;
        
        // Update status
        let mut all_completed = true;
        for i in 0..escrow.milestones.len() {
            if !escrow.milestones.get(i).unwrap().is_completed {
                all_completed = false;
                break;
            }
        }
        
        if all_completed {
            escrow.status = EscrowStatus::Completed;
            escrow.completed_at = Some(env.ledger().timestamp());
        } else {
            escrow.status = EscrowStatus::PartiallyPaid;
        }
        
        env.storage().instance().set(&DataKey::Escrow(escrow_id), &escrow);
        
        disbursed_amount
    }
    
    // ========== TÍNH TOÁN VÀ PHÂN PHỐI YIELD ==========
    
    /// Tính yield đã sinh ra từ khi phân phối lần cuối
    pub fn calculate_accumulated_yield(&self, env: &Env, escrow: &mut EscrowInfo) -> i128 {
        if escrow.yield_token.is_none() || escrow.remaining_amount <= 0 {
            return 0;
        }
        
        let now = env.ledger().timestamp();
        let time_elapsed = now - escrow.yield_distribution.last_distribution_time;
        
        if time_elapsed == 0 {
            return 0;
        }
        
        // Công thức tính yield đơn giản:
        // Yield = Principal * Rate * (Time / Year)
        // Với rate là basis points (10000 = 100%)
        let year_in_seconds: u64 = 365 * 24 * 60 * 60; // 31,536,000 giây
        
        let principal = escrow.remaining_amount;
        let rate = escrow.yield_rate_bps as i128;
        
        // principal * rate * time_elapsed / (10000 * year_in_seconds)
        let numerator = principal * rate * (time_elapsed as i128);
        let denominator = 10000i128 * (year_in_seconds as i128);
        
        numerator / denominator
    }
    
    pub fn calculate_and_distribute_yield(
        env: &Env,
        escrow: &mut EscrowInfo,
    ) -> i128 {
        if escrow.yield_token.is_none() || escrow.remaining_amount <= 0 {
            return 0;
        }
        
        let yield_earned = Self::calculate_accumulated_yield(env, escrow);
        
        if yield_earned > 0 {
            escrow.yield_distribution.accumulated_yield += yield_earned;
            escrow.yield_distribution.last_distribution_time = env.ledger().timestamp();
            
            // Trong thực tế, bạn có thể:
            // 1. Phân phối yield cho buyer và seller theo tỷ lệ
            // 2. Hoặc reinvest yield để tăng trưởng kép
            // 3. Hoặc chuyển yield vào một quỹ riêng
            
            env.events().publish(
                (Symbol::new(env, "yield_accumulated"), escrow.id),
                (yield_earned, escrow.yield_distribution.accumulated_yield),
            );
        }
        
        yield_earned
    }
    
    /// Thu hoạch yield - chuyển yield đã tích lũy cho các bên
    pub fn harvest_yield(
        env: Env,
        escrow_id: u64,
        caller: Address,
    ) -> i128 {
        caller.require_auth();
        
        let mut escrow = Self::get_escrow_internal(&env, escrow_id);
        
        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowError::NotAuthorized);
        }
        
        // Cập nhật yield mới nhất
        let new_yield = Self::calculate_accumulated_yield(&env, &mut escrow);
        if new_yield > 0 {
            escrow.yield_distribution.accumulated_yield += new_yield;
            escrow.yield_distribution.last_distribution_time = env.ledger().timestamp();
        }
        
        let harvested = escrow.yield_distribution.accumulated_yield;
        
        if harvested > 0 {
            // Phân phối yield: 60% cho buyer (người đặt cọc), 40% cho seller (khuyến khích)
            let buyer_share = (harvested * 60) / 100;
            let seller_share = harvested - buyer_share;
            
            if let Some(yield_token_addr) = &escrow.yield_token {
                let yield_client = TokenClient::new(&env, yield_token_addr);
                
                if buyer_share > 0 {
                    yield_client.transfer(
                        &env.current_contract_address(),
                        &escrow.buyer,
                        &buyer_share,
                    );
                }
                
                if seller_share > 0 {
                    yield_client.transfer(
                        &env.current_contract_address(),
                        &escrow.seller,
                        &seller_share,
                    );
                }
            }
            
            escrow.yield_distribution.accumulated_yield = 0;
            escrow.yield_distribution.total_yield_distributed += harvested;
            
            env.storage().instance().set(&DataKey::Escrow(escrow_id), &escrow);
            
            env.events().publish(
                (Symbol::new(&env, "yield_harvested"), escrow_id),
                (harvested, buyer_share, seller_share),
            );
        }
        
        harvested
    }
    
    // ========== CÁC HÀM HỖ TRỢ ==========
    
    fn get_escrow_internal(env: &Env, escrow_id: u64) -> EscrowInfo {
        env.storage()
            .instance()
            .get(&DataKey::Escrow(escrow_id))
            .unwrap_or_else(|| panic_with_error!(env, EscrowError::NotFound))
    }
    
    fn get_user_escrows(env: &Env, user: &Address) -> Vec<u64> {
        env.storage()
            .instance()
            .get(&DataKey::UserEscrows(user.clone()))
            .unwrap_or_else(|| Vec::new(env))
    }
    
    fn disburse_funds(env: &Env, escrow: &mut EscrowInfo, amount: i128) -> i128 {
        if amount <= 0 || amount > escrow.remaining_amount {
            return 0;
        }
        
        // Quyết định token nào để giải ngân
        // Nếu có yield_token, có thể giải ngân bằng deposit_token hoặc yield_token
        let token_to_disburse = match &escrow.yield_token {
            Some(yield_token_addr) => yield_token_addr,
            None => &escrow.deposit_token,
        };
        
        let token_client = TokenClient::new(env, token_to_disburse);
        
        // Transfer to seller
        token_client.transfer(
            &env.current_contract_address(),
            &escrow.seller,
            &amount,
        );
        
        env.events().publish(
            (Symbol::new(env, "funds_disbursed"), escrow.id),
            (escrow.seller.clone(), amount),
        );
        
        amount
    }
    
    // ========== HỦY ESCROW VÀ HOÀN TIỀN ==========
    
    pub fn cancel_escrow(env: Env, escrow_id: u64, caller: Address) {
        caller.require_auth();
        
        let mut escrow = Self::get_escrow_internal(&env, escrow_id);
        
        if caller != escrow.buyer && caller != escrow.seller {
            panic_with_error!(&env, EscrowError::NotAuthorized);
        }
        
        if escrow.status != EscrowStatus::Active && escrow.status != EscrowStatus::PartiallyPaid {
            panic_with_error!(&env, EscrowError::InvalidStatus);
        }
        
        let now = env.ledger().timestamp();
        if now > escrow.expiry_time {
            escrow.status = EscrowStatus::Cancelled;
        }
        
        // Tính yield trước khi refund
        let yield_earned = Self::calculate_and_distribute_yield(&env, &mut escrow);
        
        // Hoàn tiền cho buyer (cả yield nếu có)
        let token_client = TokenClient::new(&env, &escrow.deposit_token);
        token_client.transfer(
            &env.current_contract_address(),
            &escrow.buyer,
            &escrow.remaining_amount,
        );
        
        escrow.status = EscrowStatus::Refunded;
        env.storage().instance().set(&DataKey::Escrow(escrow_id), &escrow);
        
        env.events().publish(
            (Symbol::new(&env, "escrow_cancelled"), escrow_id),
            (escrow.buyer, escrow.remaining_amount, yield_earned),
        );
    }
    
    // ========== TRUY VẤN THÔNG TIN ==========
    
    pub fn get_escrow(env: Env, escrow_id: u64) -> EscrowInfo {
        Self::get_escrow_internal(&env, escrow_id)
    }
    
    pub fn get_user_escrow_list(env: Env, user: Address) -> Vec<u64> {
        Self::get_user_escrows(&env, &user)
    }
    
    pub fn get_contract_balance(env: Env, token: Address) -> i128 {
        let token_client = TokenClient::new(&env, &token);
        token_client.balance(&env.current_contract_address())
    }
    
    pub fn get_current_yield(env: Env, escrow_id: u64) -> i128 {
        let mut escrow = Self::get_escrow_internal(&env, escrow_id);
        Self::calculate_accumulated_yield(&env, &mut escrow)
    }
}

// ========== TESTS (thêm vào nếu cần) ==========
// #[cfg(test)]
// mod test;