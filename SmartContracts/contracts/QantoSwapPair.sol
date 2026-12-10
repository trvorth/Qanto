// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";

/**
 * @title QantoSwapPair
 * @notice Constant-product liquidity pool for two ERC20 tokens.
 *
 * @dev The pool follows the Uniswap V2 design: reserves are tracked per token,
 *      swaps preserve the constant-product invariant `x * y = k` after the
 *      fee is deducted, and liquidity providers hold an LP token whose supply
 *      is proportional to their share of the reserves.
 *
 *      Safety properties enforced here:
 *
 *      - The `lock` modifier serializes every state-changing operation, so a
 *        malicious token cannot re-enter the pool mid-swap.
 *      - `MINIMUM_LIQUIDITY` is minted to `address(0)` on the first deposit
 *        and can never be redeemed. This removes the first-depositor share
 *        inflation attack, where an attacker seeds a pool with a tiny
 *        donation and then donates a large amount to capture the next
 *        depositor's proportional liquidity.
 *      - A swap may never leave the invariant violated: the post-swap
 *        balances, adjusted for the fee, must satisfy `k' >= k`.
 *      - Output amounts are bounded by the reserves, so a swap can never
 *        drain more than the pool holds.
 *      - Flash swaps are deliberately NOT supported: `swap` reverts when
 *        non-empty callback data is supplied rather than shipping a
 *        half-implemented callback path.
 */
contract QantoSwapPair {
    using SafeERC20 for IERC20;

    /// @notice Minimum liquidity permanently locked in the pool.
    uint256 public constant MINIMUM_LIQUIDITY = 10 ** 3;

    /// @notice Swap fee in hundredths of a bip (30 = 0.30%).
    uint256 public constant FEE_NUMERATOR = 30;
    /// @notice Swap fee denominator (10000 = 100%).
    uint256 public constant FEE_DENOMINATOR = 10000;

    /// @notice Maximum ratio of the fee that may be redirected to the protocol.
    uint256 public constant PROTOCOL_FEE_SHARE = 5; // 5 bps of the 30 bps total

    address public immutable factory;
    address public token0;
    address public token1;

    uint112 private reserve0;
    uint112 private reserve1;
    uint32 private blockTimestampLast;

    /// @notice Reserve product at the last liquidity event, for protocol fees.
    uint256 public kLast;

    /// @notice Total LP token supply.
    uint256 public totalSupply;
    /// @notice LP balance by holder.
    mapping(address => uint256) public balanceOf;
    /// @notice LP allowance.
    mapping(address => mapping(address => uint256)) public allowance;

    // ─── Events ────────────────────────────────────────────────────────────────

    event Mint(address indexed sender, uint256 amount0, uint256 amount1);
    event Burn(address indexed sender, uint256 amount0, uint256 amount1, address indexed to);
    event Swap(
        address indexed sender,
        uint256 amount0In,
        uint256 amount1In,
        uint256 amount0Out,
        uint256 amount1Out,
        address indexed to
    );
    event Sync(uint112 reserve0, uint112 reserve1);

    // ─── Errors ────────────────────────────────────────────────────────────────

    error Forbidden();
    error InsufficientLiquidityMinted();
    error InsufficientLiquidityBurned();
    error InsufficientOutputAmount();
    error InsufficientInputAmount();
    error InsufficientLiquidity();
    error KInvariantViolated();
    error InvalidToAddress();
    error FlashSwapNotSupported();
    error ZeroAddress();
    error ZeroAmount();
    error InsufficientAllowance();
    error InsufficientBalance();
    error IdenticalAddresses();

    /// @notice Reentrancy guard state.
    uint256 private _locked = 1;

    modifier lock() {
        if (_locked != 1) revert Forbidden();
        _locked = 0;
        _;
        _locked = 1;
    }

    constructor() {
        factory = msg.sender;
    }

    // ─── Initialization ────────────────────────────────────────────────────────

    /**
     * @notice Bind the pair to its two tokens. Callable only by the factory.
     */
    function initialize(address _token0, address _token1) external {
        if (msg.sender != factory) revert Forbidden();
        if (_token0 == address(0) || _token1 == address(0)) revert ZeroAddress();
        if (_token0 == _token1) revert IdenticalAddresses();
        token0 = _token0;
        token1 = _token1;
    }

    // ─── Views ─────────────────────────────────────────────────────────────────

    /// @notice Current reserves and the timestamp of the last reserve update.
    function getReserves()
        public
        view
        returns (uint112 _reserve0, uint112 _reserve1, uint32 _blockTimestampLast)
    {
        _reserve0 = reserve0;
        _reserve1 = reserve1;
        _blockTimestampLast = blockTimestampLast;
    }

    // ─── LP token ──────────────────────────────────────────────────────────────

    function transfer(address to, uint256 value) external returns (bool) {
        _transfer(msg.sender, to, value);
        return true;
    }

    function transferFrom(address from, address to, uint256 value) external returns (bool) {
        uint256 allowed = allowance[from][msg.sender];
        if (allowed != type(uint256).max) {
            if (allowed < value) revert InsufficientAllowance();
            unchecked {
                allowance[from][msg.sender] = allowed - value;
            }
        }
        _transfer(from, to, value);
        return true;
    }

    function approve(address spender, uint256 value) external returns (bool) {
        allowance[msg.sender][spender] = value;
        return true;
    }

    function _transfer(address from, address to, uint256 value) internal {
        if (to == address(0)) revert ZeroAddress();
        uint256 balance = balanceOf[from];
        if (balance < value) revert InsufficientBalance();
        unchecked {
            balanceOf[from] = balance - value;
            balanceOf[to] += value;
        }
    }

    function _mintLp(address to, uint256 value) internal {
        totalSupply += value;
        unchecked {
            balanceOf[to] += value;
        }
    }

    function _burnLp(address from, uint256 value) internal {
        uint256 balance = balanceOf[from];
        if (balance < value) revert InsufficientBalance();
        unchecked {
            balanceOf[from] = balance - value;
        }
        totalSupply -= value;
    }

    // ─── Liquidity ─────────────────────────────────────────────────────────────

    /**
     * @notice Deposit tokens and mint LP tokens to `to`.
     * @dev The caller must have transferred the tokens to this pair first.
     */
    function mint(address to) external lock returns (uint256 liquidity) {
        if (to == address(0)) revert ZeroAddress();

        (uint112 _reserve0, uint112 _reserve1, ) = getReserves();
        uint256 balance0 = IERC20(token0).balanceOf(address(this));
        uint256 balance1 = IERC20(token1).balanceOf(address(this));
        uint256 amount0 = balance0 - _reserve0;
        uint256 amount1 = balance1 - _reserve1;

        uint256 _totalSupply = totalSupply;
        if (_totalSupply == 0) {
            liquidity = _sqrt(amount0 * amount1) - MINIMUM_LIQUIDITY;
            // Lock the minimum liquidity forever: it can never be redeemed,
            // which is what makes the first-depositor attack unprofitable.
            _mintLp(address(0), MINIMUM_LIQUIDITY);
        } else {
            liquidity = (amount0 * _totalSupply) / _reserve0;
            uint256 liquidityB = (amount1 * _totalSupply) / _reserve1;
            if (liquidityB < liquidity) liquidity = liquidityB;
        }

        if (liquidity == 0) revert InsufficientLiquidityMinted();
        _mintLp(to, liquidity);

        _update(balance0, balance1, _reserve0, _reserve1);
        emit Mint(msg.sender, amount0, amount1);
    }

    /**
     * @notice Redeem this pair's LP tokens for the underlying reserves.
     */
    function burn(address to) external lock returns (uint256 amount0, uint256 amount1) {
        if (to == address(0)) revert ZeroAddress();

        (uint112 _reserve0, uint112 _reserve1, ) = getReserves();
        uint256 balance0 = IERC20(token0).balanceOf(address(this));
        uint256 balance1 = IERC20(token1).balanceOf(address(this));
        uint256 liquidity = balanceOf[address(this)];

        uint256 _totalSupply = totalSupply;
        amount0 = (liquidity * balance0) / _totalSupply;
        amount1 = (liquidity * balance1) / _totalSupply;
        if (amount0 == 0 || amount1 == 0) revert InsufficientLiquidityBurned();

        _burnLp(address(this), liquidity);
        IERC20(token0).safeTransfer(to, amount0);
        IERC20(token1).safeTransfer(to, amount1);

        balance0 = IERC20(token0).balanceOf(address(this));
        balance1 = IERC20(token1).balanceOf(address(this));
        _update(balance0, balance1, _reserve0, _reserve1);
        emit Burn(msg.sender, amount0, amount1, to);
    }

    // ─── Swap ──────────────────────────────────────────────────────────────────

    /**
     * @notice Swap `amount0Out` of token0 for `amount1Out` of token1 (or vice versa).
     * @dev Flash swaps are not supported: supplying callback data reverts.
     */
    function swap(uint256 amount0Out, uint256 amount1Out, address to, bytes calldata data)
        external
        lock
    {
        if (amount0Out == 0 && amount1Out == 0) revert InsufficientOutputAmount();
        if (to == address(0) || to == token0 || to == token1) revert InvalidToAddress();
        if (data.length != 0) revert FlashSwapNotSupported();

        (uint112 _reserve0, uint112 _reserve1, ) = getReserves();
        if (amount0Out >= _reserve0 || amount1Out >= _reserve1) revert InsufficientLiquidity();

        uint256 balance0;
        uint256 balance1;
        {
            // Scope to keep the stack depth within the EVM limit.
            address _token0 = token0;
            address _token1 = token1;
            if (amount0Out > 0) IERC20(_token0).safeTransfer(to, amount0Out);
            if (amount1Out > 0) IERC20(_token1).safeTransfer(to, amount1Out);
            balance0 = IERC20(_token0).balanceOf(address(this));
            balance1 = IERC20(_token1).balanceOf(address(this));
        }

        uint256 amount0In = balance0 > _reserve0 - amount0Out ? balance0 - (_reserve0 - amount0Out) : 0;
        uint256 amount1In = balance1 > _reserve1 - amount1Out ? balance1 - (_reserve1 - amount1Out) : 0;
        if (amount0In == 0 && amount1In == 0) revert InsufficientInputAmount();

        {
            // Constant-product invariant, adjusted for the fee. The fee is
            // credited to the pool by inflating the input balance.
            uint256 balance0Adjusted = balance0 * FEE_DENOMINATOR - amount0In * FEE_NUMERATOR;
            uint256 balance1Adjusted = balance1 * FEE_DENOMINATOR - amount1In * FEE_NUMERATOR;
            if (
                balance0Adjusted * balance1Adjusted
                    < uint256(_reserve0) * uint256(_reserve1) * (FEE_DENOMINATOR ** 2)
            ) {
                revert KInvariantViolated();
            }
        }

        _update(balance0, balance1, _reserve0, _reserve1);
        emit Swap(msg.sender, amount0In, amount1In, amount0Out, amount1Out, to);
    }

    // ─── Sync / skim ───────────────────────────────────────────────────────────

    /**
     * @notice Force the reserves to match the pool's actual balances.
     */
    function sync() external lock {
        _update(
            IERC20(token0).balanceOf(address(this)),
            IERC20(token1).balanceOf(address(this)),
            reserve0,
            reserve1
        );
    }

    /**
     * @notice Withdraw any tokens that exceed the recorded reserves.
     */
    function skim(address to) external lock {
        if (to == address(0)) revert ZeroAddress();
        address _token0 = token0;
        address _token1 = token1;
        uint256 balance0 = IERC20(_token0).balanceOf(address(this));
        uint256 balance1 = IERC20(_token1).balanceOf(address(this));
        uint256 amount0 = balance0 - reserve0;
        uint256 amount1 = balance1 - reserve1;
        if (amount0 > 0) IERC20(_token0).safeTransfer(to, amount0);
        if (amount1 > 0) IERC20(_token1).safeTransfer(to, amount1);
    }

    // ─── Internals ─────────────────────────────────────────────────────────────

    /**
     * @dev Write the new reserves and emit `Sync`.
     */
    function _update(uint256 balance0, uint256 balance1, uint112 _reserve0, uint112 _reserve1)
        private
    {
        require(balance0 <= type(uint112).max && balance1 <= type(uint112).max, "QantoSwap: OVERFLOW");
        reserve0 = uint112(balance0);
        reserve1 = uint112(balance1);
        blockTimestampLast = uint32(block.timestamp % 2 ** 32);
        emit Sync(reserve0, reserve1);
    }

    /**
     * @dev Integer square root (Babylonian method), matching Uniswap V2.
     */
    function _sqrt(uint256 y) private pure returns (uint256 z) {
        if (y > 3) {
            z = y;
            uint256 x = y / 2 + 1;
            while (x < z) {
                z = x;
                x = (y / x + x) / 2;
            }
        } else if (y != 0) {
            z = 1;
        }
    }
}
