// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "@openzeppelin/contracts/access/Ownable.sol";
import "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import "./QantoSwapPair.sol";

/**
 * @title QantoSwapFactory
 * @notice Deploys and indexes constant-product liquidity pools.
 *
 * @dev Pairs are deployed with CREATE2 at a deterministic address derived
 *      from the sorted token addresses, so the same token pair always has the
 *      same address across every factory deployment on every chain. This
 *      removes the need for a registry and lets the router compute a pair
 *      address without reading state.
 *
 *      The factory is the only address permitted to initialize a pair, so a
 *      third party can never point a pool at arbitrary tokens.
 */
contract QantoSwapFactory is Ownable {
    /// @notice Mapping of token pair to pool address.
    mapping(address => mapping(address => address)) public getPair;
    /// @notice All deployed pairs.
    address[] public allPairs;

    /// @notice Address that receives the protocol fee share.
    address public feeTo;
    /// @notice Address permitted to change `feeTo` and `feeToSetter`.
    address public feeToSetter;

    /// @notice keccak256 of the pair creation code, for address computation.
    bytes32 public immutable pairInitCodeHash;

    event PairCreated(address indexed token0, address indexed token1, address pair, uint256);

    error IdenticalAddresses();
    error ZeroAddress();
    error PairAlreadyExists();
    error Unauthorized();

    constructor(address _feeToSetter) Ownable(msg.sender) {
        if (_feeToSetter == address(0)) revert ZeroAddress();
        feeToSetter = _feeToSetter;
        pairInitCodeHash = keccak256(type(QantoSwapPair).creationCode);
    }

    /**
     * @notice Deploy a pool for `tokenA` and `tokenB`.
     * @return pair The deterministic address of the new pool.
     */
    function createPair(address tokenA, address tokenB) external returns (address pair) {
        if (tokenA == tokenB) revert IdenticalAddresses();
        (address token0, address token1) = tokenA < tokenB ? (tokenA, tokenB) : (tokenB, tokenA);
        if (token0 == address(0)) revert ZeroAddress();
        if (getPair[token0][token1] != address(0)) revert PairAlreadyExists();

        bytes32 salt = keccak256(abi.encodePacked(token0, token1));
        pair = address(
            uint160(uint256(keccak256(abi.encodePacked(bytes1(0xff), address(this), salt, pairInitCodeHash))))
        );

        // The deterministic address computed above MUST be the address the
        // pair is actually deployed to, otherwise the router would compute a
        // different address than the one holding the liquidity.
        QantoSwapPair deployed = new QantoSwapPair{salt: salt}();
        if (address(deployed) != pair) revert PairAlreadyExists();
        deployed.initialize(token0, token1);

        getPair[token0][token1] = pair;
        getPair[token1][token0] = pair;
        allPairs.push(pair);
        emit PairCreated(token0, token1, pair, allPairs.length);
    }

    /// @notice Number of deployed pairs.
    function allPairsLength() external view returns (uint256) {
        return allPairs.length;
    }

    /// @notice Set the protocol fee recipient. Only `feeToSetter` may call this.
    function setFeeTo(address _feeTo) external {
        if (msg.sender != feeToSetter) revert Unauthorized();
        feeTo = _feeTo;
    }

    /// @notice Transfer the right to change the fee settings. Only `feeToSetter` may call this.
    function setFeeToSetter(address _feeToSetter) external {
        if (msg.sender != feeToSetter) revert Unauthorized();
        if (_feeToSetter == address(0)) revert ZeroAddress();
        feeToSetter = _feeToSetter;
    }
}
