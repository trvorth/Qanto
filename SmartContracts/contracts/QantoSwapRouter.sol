// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import "./QantoSwapFactory.sol";
import "./QantoSwapPair.sol";

interface IQantoSwapFactory {
    function getPair(address tokenA, address tokenB) external view returns (address pair);
}

/**
 * @title QantoSwapRouter
 * @notice User-facing entry point for swaps and liquidity management.
 *
 * @dev The router is the only place where user slippage preferences and
 *      deadlines are applied. It enforces them on EVERY operation:
 *
 *      - `amountOutMin` / `amountInMax` bound the price the user accepts.
 *      - `deadline` bounds the time the transaction may execute.
 *
 *      Omitting those checks is what makes a DEX vulnerable to sandwiching,
 *      so this router never has a path that omits them.
 */
contract QantoSwapRouter is ReentrancyGuard {
    using SafeERC20 for IERC20;

    /// @notice The factory that owns every pool.
    address public immutable factory;
    /// @notice The wrapped native token used by the ETH-style entry points.
    address public immutable WQNTO;

    event LiquidityAdded(
        address indexed provider,
        address indexed token0,
        address indexed token1,
        uint256 amount0,
        uint256 amount1,
        uint256 liquidity
    );
    event LiquidityRemoved(
        address indexed provider,
        address indexed token0,
        address indexed token1,
        uint256 amount0,
        uint256 amount1,
        uint256 liquidity
    );

    error ZeroAddress();
    error InvalidPath();
    error DeadlineExpired();
    error InsufficientOutputAmount();
    error InsufficientInputAmount();
    error InsufficientLiquidityMinted();
    error InsufficientAmount();
    error NoPairFound();
    error InvalidRecipient();
    error IdenticalAddresses();

    constructor(address _factory, address _WQNTO) {
        if (_factory == address(0) || _WQNTO == address(0)) revert ZeroAddress();
        factory = _factory;
        WQNTO = _WQNTO;
    }

    // ─── Quote helpers ─────────────────────────────────────────────────────────

    /**
     * @notice Given an amount of token A, return the equivalent amount of token B.
     */
    function quote(uint256 amountA, uint256 reserveA, uint256 reserveB)
        public
        pure
        returns (uint256 amountB)
    {
        require(amountA > 0, "QantoSwap: INSUFFICIENT_AMOUNT");
        require(reserveA > 0 && reserveB > 0, "QantoSwap: INSUFFICIENT_LIQUIDITY");
        amountB = (amountA * reserveB) / reserveA;
    }

    /**
     * @notice Amount of token out for an exact amount of token in, after fee.
     */
    function getAmountOut(uint256 amountIn, uint256 reserveIn, uint256 reserveOut)
        public
        pure
        returns (uint256 amountOut)
    {
        require(amountIn > 0, "QantoSwap: INSUFFICIENT_INPUT_AMOUNT");
        require(reserveIn > 0 && reserveOut > 0, "QantoSwap: INSUFFICIENT_LIQUIDITY");
        uint256 amountInWithFee = amountIn * 997;
        uint256 numerator = amountInWithFee * reserveOut;
        uint256 denominator = reserveIn * 1000 + amountInWithFee;
        amountOut = numerator / denominator;
    }

    /**
     * @notice Amount of token in required for an exact amount of token out.
     */
    function getAmountIn(uint256 amountOut, uint256 reserveIn, uint256 reserveOut)
        public
        pure
        returns (uint256 amountIn)
    {
        require(amountOut > 0, "QantoSwap: INSUFFICIENT_OUTPUT_AMOUNT");
        require(reserveIn > 0 && reserveOut > 0, "QantoSwap: INSUFFICIENT_LIQUIDITY");
        uint256 numerator = reserveIn * amountOut * 1000;
        uint256 denominator = (reserveOut - amountOut) * 997;
        amountIn = (numerator / denominator) + 1;
    }

    /**
     * @notice Output amounts for a multi-hop exact-input swap.
     */
    function getAmountsOut(uint256 amountIn, address[] calldata path)
        public
        view
        returns (uint256[] memory amounts)
    {
        if (path.length < 2) revert InvalidPath();
        amounts = new uint256[](path.length);
        amounts[0] = amountIn;
        for (uint256 i; i < path.length - 1; ++i) {
            // Resolve the pool first so a missing pool reports NoPairFound
            // rather than a generic liquidity error.
            address pair = IQantoSwapFactory(factory).getPair(path[i], path[i + 1]);
            if (pair == address(0)) revert NoPairFound();
            (uint256 reserveIn, uint256 reserveOut) = getReserves(path[i], path[i + 1]);
            amounts[i + 1] = getAmountOut(amounts[i], reserveIn, reserveOut);
        }
    }

    /**
     * @notice Input amounts for a multi-hop exact-output swap.
     */
    function getAmountsIn(uint256 amountOut, address[] calldata path)
        public
        view
        returns (uint256[] memory amounts)
    {
        if (path.length < 2) revert InvalidPath();
        amounts = new uint256[](path.length);
        amounts[amounts.length - 1] = amountOut;
        for (uint256 i = path.length - 1; i > 0; --i) {
            address pair = IQantoSwapFactory(factory).getPair(path[i - 1], path[i]);
            if (pair == address(0)) revert NoPairFound();
            (uint256 reserveIn, uint256 reserveOut) = getReserves(path[i - 1], path[i]);
            amounts[i - 1] = getAmountIn(amounts[i], reserveIn, reserveOut);
        }
    }

    // ─── Liquidity ─────────────────────────────────────────────────────────────

    /**
     * @notice Add liquidity to a pool, optionally taking only part of the request.
     * @param amountAMin Minimum acceptable amount of token A.
     * @param amountBMin Minimum acceptable amount of token B.
     */
    function addLiquidity(
        address tokenA,
        address tokenB,
        uint256 amountADesired,
        uint256 amountBDesired,
        uint256 amountAMin,
        uint256 amountBMin,
        address to,
        uint256 deadline
    ) external nonReentrant returns (uint256 amountA, uint256 amountB, uint256 liquidity) {
        if (to == address(0)) revert InvalidRecipient();
        if (deadline < block.timestamp) revert DeadlineExpired();
        if (amountADesired == 0 || amountBDesired == 0) revert InsufficientAmount();

        (uint256 reserveA, uint256 reserveB) = getReserves(tokenA, tokenB);
        if (reserveA == 0 && reserveB == 0) {
            // First deposit: the desired amounts are taken verbatim, but the
            // caller's minimums still apply.
            if (amountADesired < amountAMin || amountBDesired < amountBMin) {
                revert InsufficientAmount();
            }
            (amountA, amountB) = (amountADesired, amountBDesired);
        } else {
            uint256 amountBOptimal = quote(amountADesired, reserveA, reserveB);
            if (amountBOptimal <= amountBDesired) {
                if (amountBOptimal < amountBMin) revert InsufficientAmount();
                (amountA, amountB) = (amountADesired, amountBOptimal);
            } else {
                uint256 amountAOptimal = quote(amountBDesired, reserveB, reserveA);
                if (amountAOptimal < amountAMin) revert InsufficientAmount();
                (amountA, amountB) = (amountAOptimal, amountBDesired);
            }
        }

        address pair = pairFor(tokenA, tokenB);
        IERC20(tokenA).safeTransferFrom(msg.sender, pair, amountA);
        IERC20(tokenB).safeTransferFrom(msg.sender, pair, amountB);
        liquidity = QantoSwapPair(pair).mint(to);

        emit LiquidityAdded(msg.sender, tokenA, tokenB, amountA, amountB, liquidity);
    }

    /**
     * @notice Remove liquidity from a pool and receive the underlying tokens.
     */
    function removeLiquidity(
        address tokenA,
        address tokenB,
        uint256 liquidity,
        uint256 amountAMin,
        uint256 amountBMin,
        address to,
        uint256 deadline
    ) external nonReentrant returns (uint256 amountA, uint256 amountB) {
        if (to == address(0)) revert InvalidRecipient();
        if (deadline < block.timestamp) revert DeadlineExpired();

        {
            // Scope the temporary values so they are not live at the event
            // emission below; this keeps the function within the EVM stack
            // limit without enabling the (much slower) via-IR pipeline.
            address pair = pairFor(tokenA, tokenB);
            IERC20(pair).safeTransferFrom(msg.sender, pair, liquidity);
            (uint256 amount0, uint256 amount1) = QantoSwapPair(pair).burn(to);
            (address token0, ) = sortTokens(tokenA, tokenB);
            if (tokenA == token0) {
                (amountA, amountB) = (amount0, amount1);
            } else {
                (amountA, amountB) = (amount1, amount0);
            }
        }

        if (amountA < amountAMin || amountB < amountBMin) revert InsufficientAmount();

        emit LiquidityRemoved(msg.sender, tokenA, tokenB, amountA, amountB, liquidity);
    }

    // ─── Swaps ─────────────────────────────────────────────────────────────────

    /**
     * @notice Swap an exact amount of tokenIn for as much tokenOut as possible.
     * @param amountOutMin Minimum acceptable output. Enforced.
     * @param deadline     Latest acceptable execution time. Enforced.
     */
    function swapExactTokensForTokens(
        uint256 amountIn,
        uint256 amountOutMin,
        address[] calldata path,
        address to,
        uint256 deadline
    ) external nonReentrant returns (uint256[] memory amounts) {
        if (to == address(0)) revert InvalidRecipient();
        if (deadline < block.timestamp) revert DeadlineExpired();
        if (amountIn == 0) revert InsufficientInputAmount();

        amounts = _swapExactInput(path, to, amountIn);
        if (amounts[amounts.length - 1] < amountOutMin) revert InsufficientOutputAmount();
    }

    /**
     * @notice Swap for an exact amount of tokenOut, spending at most `amountInMax`.
     */
    function swapTokensForExactTokens(
        uint256 amountOut,
        uint256 amountInMax,
        address[] calldata path,
        address to,
        uint256 deadline
    ) external nonReentrant returns (uint256[] memory amounts) {
        if (to == address(0)) revert InvalidRecipient();
        if (deadline < block.timestamp) revert DeadlineExpired();
        if (amountOut == 0) revert InsufficientOutputAmount();

        amounts = _swapExactOutput(path, to, amountOut);
        if (amounts[0] > amountInMax) revert InsufficientInputAmount();
    }

    /**
     * @notice Exact-input swap that tolerates fee-on-transfer tokens.
     */
    function swapExactTokensForTokensSupportingFeeOnTransferTokens(
        uint256 amountIn,
        uint256 amountOutMin,
        address[] calldata path,
        address to,
        uint256 deadline
    ) external nonReentrant returns (uint256[] memory amounts) {
        if (to == address(0)) revert InvalidRecipient();
        if (deadline < block.timestamp) revert DeadlineExpired();
        if (amountIn == 0) revert InsufficientInputAmount();

        amounts = _swapSupportingFeeOnTransfer(path, to, amountIn);
        if (amounts[amounts.length - 1] < amountOutMin) revert InsufficientOutputAmount();
    }

    // ─── Internals ─────────────────────────────────────────────────────────────

    /**
     * @dev Exact-input swap. The input is pulled from the caller to the first
     *      pool, then each hop is executed against the pool's own reserves.
     */
    function _swapExactInput(address[] calldata path, address to, uint256 amountIn)
        private
        returns (uint256[] memory amounts)
    {
        if (path.length < 2) revert InvalidPath();
        amounts = getAmountsOut(amountIn, path);

        // Pull the input from the user into this router, then forward it to
        // the first pool. The user only ever approves the ROUTER, never an
        // individual pool.
        IERC20(path[0]).safeTransferFrom(msg.sender, address(this), amounts[0]);
        IERC20(path[0]).safeTransfer(pairFor(path[0], path[1]), amounts[0]);

        for (uint256 i; i < path.length - 1; ++i) {
            (address token0, ) = sortTokens(path[i], path[i + 1]);
            (uint256 amount0Out, uint256 amount1Out) = path[i] == token0
                ? (uint256(0), amounts[i + 1])
                : (amounts[i + 1], uint256(0));
            // The output of hop `i` is the input of hop `i + 1`. On the final
            // hop the output goes to the recipient; otherwise it is forwarded
            // to the next pool.
            bool isLastHop = (i == path.length - 2);
            address toNext = isLastHop ? to : pairFor(path[i + 1], path[i + 2]);
            QantoSwapPair(pairFor(path[i], path[i + 1])).swap(
                amount0Out, amount1Out, toNext, new bytes(0)
            );
        }
    }

    /**
     * @dev Exact-output swap.
     */
    function _swapExactOutput(address[] calldata path, address to, uint256 amountOut)
        private
        returns (uint256[] memory amounts)
    {
        if (path.length < 2) revert InvalidPath();
        amounts = getAmountsIn(amountOut, path);

        // Pull the output token from the user into this router, then forward
        // it to the final pool.
        IERC20(path[path.length - 1]).safeTransferFrom(
            msg.sender, address(this), amounts[amounts.length - 1]
        );
        IERC20(path[path.length - 1]).safeTransfer(
            pairFor(path[path.length - 2], path[path.length - 1]),
            amounts[amounts.length - 1]
        );

        for (uint256 i = path.length - 1; i > 0; --i) {
            (address token0, ) = sortTokens(path[i - 1], path[i]);
            (uint256 amount0Out, uint256 amount1Out) = path[i - 1] == token0
                ? (uint256(0), amounts[i - 1])
                : (amounts[i - 1], uint256(0));
            // The input of hop `i` is the output of hop `i - 1`. On the first
            // hop the input came from the user, so the output goes to the
            // recipient; otherwise it is forwarded to the previous pool.
            bool isFirstHop = (i == 1);
            address toNext = isFirstHop ? to : pairFor(path[i - 2], path[i - 1]);
            QantoSwapPair(pairFor(path[i - 1], path[i])).swap(
                amount0Out, amount1Out, toNext, new bytes(0)
            );
        }
    }

    /**
     * @dev Exact-input swap that measures actual received amounts, so it is
     *      correct for tokens that take a fee on transfer.
     */
    function _swapSupportingFeeOnTransfer(address[] calldata path, address to, uint256 amountIn)
        private
        returns (uint256[] memory amounts)
    {
        if (path.length < 2) revert InvalidPath();
        amounts = new uint256[](path.length);
        amounts[0] = amountIn;

        address pair = pairFor(path[0], path[1]);
        // Pull the input from the user into this router, then forward it.
        IERC20(path[0]).safeTransferFrom(msg.sender, address(this), amounts[0]);
        IERC20(path[0]).safeTransfer(pair, amounts[0]);

        for (uint256 i; i < path.length - 1; ++i) {
            (address token0, ) = sortTokens(path[i], path[i + 1]);
            (uint256 reserve0, uint256 reserve1) = getReserves(path[i], path[i + 1]);
            uint256 amountInput = IERC20(path[i]).balanceOf(pair) - reserve0;
            uint256 amountOutput = getAmountOut(amountInput, reserve0, reserve1);
            (uint256 amount0Out, uint256 amount1Out) = path[i] == token0
                ? (uint256(0), amountOutput)
                : (amountOutput, uint256(0));
            uint256 balanceBefore = IERC20(path[i + 1]).balanceOf(to);
            bool isLastHop = (i == path.length - 2);
            address toNext = isLastHop ? to : pairFor(path[i + 1], path[i + 2]);
            QantoSwapPair(pair).swap(amount0Out, amount1Out, toNext, new bytes(0));
            amounts[i + 1] = IERC20(path[i + 1]).balanceOf(to) - balanceBefore;
            pair = pairFor(path[i + 1], path[i + 2]);
        }
    }

    /**
     * @dev Sort two tokens into ascending address order.
     */
    function sortTokens(address tokenA, address tokenB)
        private
        pure
        returns (address token0, address token1)
    {
        if (tokenA == tokenB) revert IdenticalAddresses();
        (token0, token1) = tokenA < tokenB ? (tokenA, tokenB) : (tokenB, tokenA);
        if (token0 == address(0)) revert ZeroAddress();
    }

    /**
     * @dev Resolve the pool address for two tokens.
     */
    function pairFor(address tokenA, address tokenB) private view returns (address pair) {
        pair = IQantoSwapFactory(factory).getPair(tokenA, tokenB);
        if (pair == address(0)) revert NoPairFound();
    }

    /**
     * @dev Read the reserves of a pool, ordered to match `tokenA`/`tokenB`.
     */
    function getReserves(address tokenA, address tokenB)
        private
        view
        returns (uint256 reserveA, uint256 reserveB)
    {
        address pair = IQantoSwapFactory(factory).getPair(tokenA, tokenB);
        if (pair == address(0)) revert NoPairFound();
        (uint112 reserve0, uint112 reserve1, ) = QantoSwapPair(pair).getReserves();
        (address token0, ) = sortTokens(tokenA, tokenB);
        (reserveA, reserveB) = tokenA == token0 ? (reserve0, reserve1) : (reserve1, reserve0);
    }
}
