// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "@openzeppelin/contracts/access/AccessControl.sol";
import "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import "@openzeppelin/contracts/token/ERC20/extensions/ERC20Burnable.sol";
import "@openzeppelin/contracts/token/ERC20/extensions/ERC20Pausable.sol";
import "@openzeppelin/contracts/token/ERC20/extensions/ERC20Votes.sol";
import "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import "@openzeppelin/contracts/utils/cryptography/EIP712.sol";

/**
 * @title QANTO
 * @notice BEP-20 representation of QANTO on BNB Smart Chain.
 *
 * @dev QANTO is the native asset of the Qanto Layer-0 chain, where it uses 9
 *      decimals. This BSC representation deliberately keeps the same 9-decimal
 *      base unit so that an amount means the same thing on both chains and no
 *      silent decimal rescaling can occur at the bridge boundary.
 *
 *      Supply control: the bridge contract holds `BRIDGE_ROLE` and is the only
 *      address permitted to mint. Minting is additionally bounded by
 *      `MAX_SUPPLY` and by the `u128` ceiling that the Rust relayer enforces,
 *      so a mint can never produce an amount the relayer would reject.
 *
 *      This is a bridged representation, not a claim on any reserve. The
 *      canonical supply is the Qanto chain's native QNTO.
 */
contract QANTO is ERC20, ERC20Burnable, ERC20Pausable, ERC20Votes, AccessControl, ReentrancyGuard {
    /// @notice May mint new supply (held by the bridge).
    bytes32 public constant BRIDGE_ROLE = keccak256("BRIDGE_ROLE");
    /// @notice May pause and unpause transfers.
    bytes32 public constant PAUSER_ROLE = keccak256("PAUSER_ROLE");

    /// @notice Maximum representable supply, mirroring the Qanto chain cap.
    uint256 public constant MAX_SUPPLY = 21_000_000_000 * 10 ** 9;

    /**
     * @notice Maximum amount that may be minted in a single call.
     * @dev The Rust relayer parses bridge amounts as `u128` and rejects any
     *      32-byte word whose upper half is non-zero. Mirroring that bound here
     *      keeps the contract and the relayer in agreement.
     */
    uint256 public constant MAX_MINT_AMOUNT = type(uint128).max;

    error ZeroAddress();
    error ZeroAmount();
    error SupplyCapExceeded(uint256 requested, uint256 remaining);
    error AmountExceedsMaximum(uint256 requested, uint256 maximum);
    error NotTestnet();

    event TokensMinted(address indexed to, uint256 amount, uint256 newTotalSupply);
    event TokensBurned(address indexed from, uint256 amount, uint256 newTotalSupply);
    event TestnetMinted(address indexed to, uint256 amount, uint256 newTotalSupply);

    /**
     * @param admin         Receives DEFAULT_ADMIN_ROLE and PAUSER_ROLE.
     * @param initialMinter Bridge address permitted to mint.
     * @dev EIP712 is initialized directly because QANTO does not use
     *      ERC20Permit: OZ 5.6's `Votes` (inherited via ERC20Votes) leaves the
     *      EIP712(name, version) constructor unresolved, so the most-derived
     *      contract must pass it. Signature is unchanged from the pre-votes
     *      deployment (bridge/TGE/faucet/swap compatibility).
     */
    constructor(address admin, address initialMinter) ERC20("Qanto", "QANTO") EIP712("Qanto", "1") {
        if (admin == address(0) || initialMinter == address(0)) revert ZeroAddress();
        _grantRole(DEFAULT_ADMIN_ROLE, admin);
        _grantRole(BRIDGE_ROLE, initialMinter);
        _grantRole(PAUSER_ROLE, admin);
    }

    /// @notice QANTO uses 9 decimals on every chain, matching native QNTO.
    function decimals() public pure override returns (uint8) {
        return 9;
    }

    /**
     * @notice Mint QANTO to `to`. Only the bridge may call this.
     */
    function mint(address to, uint256 amount) external onlyRole(BRIDGE_ROLE) whenNotPaused nonReentrant {
        _mintChecked(to, amount);
    }

    /**
     * @notice Testnet-only issuance (BSC chain id 97) so QNTO can be distributed
     *         and the DEX exercised with real balances before any bridge exists.
     * @dev Reverts on every other chain id - including BSC mainnet (56) - so
     *      this cannot create supply on a production chain even if the admin
     *      role is misused there. Mainnet supply can only arrive via the
     *      bridge's `mint`.
     */
    function mintTestnet(address to, uint256 amount)
        external
        onlyRole(DEFAULT_ADMIN_ROLE)
        whenNotPaused
        nonReentrant
    {
        if (block.chainid != 97) revert NotTestnet();
        _mintChecked(to, amount);
        emit TestnetMinted(to, amount, totalSupply());
    }

    function _mintChecked(address to, uint256 amount) internal {
        if (to == address(0)) revert ZeroAddress();
        if (amount == 0) revert ZeroAmount();
        if (amount > MAX_MINT_AMOUNT) revert AmountExceedsMaximum(amount, MAX_MINT_AMOUNT);

        uint256 remaining = MAX_SUPPLY - totalSupply();
        if (amount > remaining) revert SupplyCapExceeded(amount, remaining);

        _mint(to, amount);
        emit TokensMinted(to, amount, totalSupply());
    }

    /**
     * @notice Burn QANTO held by `account`. Only the bridge may call this.
     * @dev Used when QANTO returns to the Qanto chain, so the BSC supply
     *      always mirrors the amount actually held on the canonical chain.
     */
    function burnFromBridge(address account, uint256 amount)
        external
        onlyRole(BRIDGE_ROLE)
        whenNotPaused
        nonReentrant
    {
        if (account == address(0)) revert ZeroAddress();
        if (amount == 0) revert ZeroAmount();
        if (amount > MAX_MINT_AMOUNT) revert AmountExceedsMaximum(amount, MAX_MINT_AMOUNT);

        _burn(account, amount);
        emit TokensBurned(account, amount, totalSupply());
    }

    /// @notice Pause all transfers and minting.
    function pause() external onlyRole(PAUSER_ROLE) {
        _pause();
    }

    /// @notice Resume transfers and minting.
    function unpause() external onlyRole(PAUSER_ROLE) {
        _unpause();
    }

    /// @notice Remaining supply headroom before the cap.
    function remainingMintable() external view returns (uint256) {
        return MAX_SUPPLY - totalSupply();
    }

    /// @dev Single funnel for every mint/burn/transfer (OZ v5). The linearized
    ///      super chain applies pause checks (ERC20Pausable), then votes
    ///      checkpoints (ERC20Votes), then balances (ERC20). The supply cap is
    ///      enforced in `_mintChecked` before `_mint`, so it is unaffected.
    function _update(address from, address to, uint256 value)
        internal
        override(ERC20, ERC20Pausable, ERC20Votes)
    {
        super._update(from, to, value);
    }
}
