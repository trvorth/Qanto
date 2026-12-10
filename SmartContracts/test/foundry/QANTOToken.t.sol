// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {QantoBridge} from "../../contracts/QantoBridge.sol";
import {QANTO} from "../../contracts/QANTO.sol";
import {Test} from "forge-std/Test.sol";

/**
 * @notice Foundry tests for the BSC-side QANTO BEP-20 representation.
 *
 * @dev The critical cross-chain invariant is the DECIMAL COUNT and the u128
 *      amount bound: the Rust relayer parses bridge amounts as u128 and the
 *      Qanto native token uses 9 decimals. This token must therefore use 9
 *      decimals and must refuse to mint an amount the relayer would reject.
 */
contract QANTOTokenTest is Test {
    QANTO internal token;
    QantoBridge internal bridge;

    address internal admin = address(0xA11CE);
    address internal bridgeSigner = address(0xB12D6E);
    address internal alice = address(0xA11CE);

    function setUp() public {
        token = new QANTO(admin, bridgeSigner);
    }

    function test_MetadataMatchesQantoNativeStandard() public {
        assertEq(token.name(), "Qanto");
        assertEq(token.symbol(), "QANTO");
        assertEq(token.decimals(), 9, "QANTO must use 9 decimals on every chain");
    }

    function test_ConstructorGrantsRoles() public {
        assertTrue(token.hasRole(token.DEFAULT_ADMIN_ROLE(), admin));
        assertTrue(token.hasRole(token.BRIDGE_ROLE(), bridgeSigner));
        assertTrue(token.hasRole(token.PAUSER_ROLE(), admin));
    }

    function test_ConstructorRejectsZeroAddresses() public {
        vm.expectRevert(QANTO.ZeroAddress.selector);
        new QANTO(address(0), bridgeSigner);
    }

    function test_OnlyBridgeCanMint() public {
        vm.expectRevert(
            abi.encodeWithSelector(
                bytes4(keccak256("AccessControlUnauthorizedAccount(address,bytes32)")),
                alice,
                token.BRIDGE_ROLE()
            )
        );
        vm.prank(alice);
        token.mint(alice, 1e9);
    }

    function test_BridgeCanMint() public {
        vm.prank(bridgeSigner);
        token.mint(alice, 1e9);
        assertEq(token.balanceOf(alice), 1e9);
        assertEq(token.totalSupply(), 1e9);
    }

    function test_MintRejectsZeroAmount() public {
        vm.prank(bridgeSigner);
        vm.expectRevert(QANTO.ZeroAmount.selector);
        token.mint(alice, 0);
    }

    function test_MintRejectsZeroAddress() public {
        vm.prank(bridgeSigner);
        vm.expectRevert(QANTO.ZeroAddress.selector);
        token.mint(address(0), 1e9);
    }

    /**
     * @notice Minting above the u128 bound MUST be rejected.
     * @dev The relayer rejects any amount whose upper 16 bytes are non-zero.
     *      Minting such an amount would produce a balance the bridge path
     *      cannot represent.
     */
    function test_MintRejectsAmountAboveU128Max() public {
        uint256 tooBig = uint256(type(uint128).max) + 1;
        vm.expectRevert(
            abi.encodeWithSelector(
                QANTO.AmountExceedsMaximum.selector, tooBig, token.MAX_MINT_AMOUNT()
            )
        );
        vm.prank(bridgeSigner);
        token.mint(alice, tooBig);
    }

    /**
     * @notice The per-mint u128 bound is the RELAYER's limit, not the supply cap.
     * @dev The canonical supply cap (21B QANTO at 9 decimals = 2.1e19) is far
     *      below `u128::MAX` (~3.4e38), so the supply cap is always the
     *      binding constraint in practice. Both limits are asserted here so a
     *      future change to either one is caught.
     */
    function test_MintBoundsAreConsistent() public {
        assertEq(token.MAX_MINT_AMOUNT(), type(uint128).max);
        assertLt(token.MAX_SUPPLY(), token.MAX_MINT_AMOUNT());
        assertEq(token.remainingMintable(), token.MAX_SUPPLY());
    }

    /**
     * @notice Minting the whole supply cap in one call MUST succeed.
     * @dev The cap is below the u128 bound, so this is the largest amount the
     *      token can legitimately mint and it must be accepted.
     */
    function test_MintAcceptsFullSupplyCap() public {
        uint256 cap = token.MAX_SUPPLY();
        vm.prank(bridgeSigner);
        token.mint(alice, cap);
        assertEq(token.balanceOf(alice), cap);
        assertEq(token.totalSupply(), cap);
    }

    function test_MintRespectsSupplyCap() public {
        uint256 cap = token.MAX_SUPPLY();
        vm.prank(bridgeSigner);
        token.mint(alice, cap);
        assertEq(token.totalSupply(), cap);
        assertEq(token.remainingMintable(), 0);

        vm.prank(bridgeSigner);
        vm.expectRevert(
            abi.encodeWithSelector(QANTO.SupplyCapExceeded.selector, 1, 0)
        );
        token.mint(alice, 1);
    }

    function test_SupplyCapMatchesQantoCanonicalMaxSupply() public {
        // 21,000,000,000 QANTO at 9 decimals.
        assertEq(token.MAX_SUPPLY(), 21_000_000_000 * 10 ** 9);
    }

    function test_BridgeCanBurn() public {
        vm.prank(bridgeSigner);
        token.mint(alice, 1e9);

        vm.prank(bridgeSigner);
        token.burnFromBridge(alice, 1e9);

        assertEq(token.balanceOf(alice), 0);
        assertEq(token.totalSupply(), 0);
    }

    function test_NonBridgeCannotBurnFromAnotherAccount() public {
        vm.prank(bridgeSigner);
        token.mint(alice, 1e9);

        vm.expectRevert(
            abi.encodeWithSelector(
                bytes4(keccak256("AccessControlUnauthorizedAccount(address,bytes32)")),
                alice,
                token.BRIDGE_ROLE()
            )
        );
        vm.prank(alice);
        token.burnFromBridge(alice, 1e9);
    }

    function test_PauseBlocksMintAndTransfer() public {
        vm.prank(bridgeSigner);
        token.mint(alice, 1e9);

        vm.prank(admin);
        token.pause();

        vm.prank(bridgeSigner);
        vm.expectRevert();
        token.mint(alice, 1e9);

        vm.prank(alice);
        vm.expectRevert();
        token.transfer(address(0xB0B), 1e9);
    }

    function test_UnpauseRestoresTransfers() public {
        vm.prank(bridgeSigner);
        token.mint(alice, 1e9);

        vm.prank(admin);
        token.pause();
        vm.prank(admin);
        token.unpause();

        vm.prank(alice);
        token.transfer(address(0xB0B), 1e9);
        assertEq(token.balanceOf(address(0xB0B)), 1e9);
    }

    /**
     * @notice The bridge contract is the intended minter in production.
     */
    function test_BridgeContractCanBeTheMinter() public {
        address[] memory committee = new address[](1);
        committee[0] = address(0xC0);
        QantoBridge deployedBridge = new QantoBridge(admin, 1234, committee);

        QANTO bridgedToken = new QANTO(admin, address(deployedBridge));

        vm.prank(address(deployedBridge));
        bridgedToken.mint(alice, 1e9);
        assertEq(bridgedToken.balanceOf(alice), 1e9);
    }

    // ---- Testnet-only issuance -------------------------------------------

    function test_MintTestnetWorksOnChain97() public {
        vm.chainId(97);
        vm.prank(admin);
        token.mintTestnet(alice, 1e9);
        assertEq(token.balanceOf(alice), 1e9);
    }

    function test_MintTestnetRevertsOnMainnetChainId() public {
        vm.chainId(56);
        vm.prank(admin);
        vm.expectRevert(QANTO.NotTestnet.selector);
        token.mintTestnet(alice, 1e9);
    }

    function test_MintTestnetRevertsOnEthereumChainId() public {
        vm.chainId(1);
        vm.prank(admin);
        vm.expectRevert(QANTO.NotTestnet.selector);
        token.mintTestnet(alice, 1e9);
    }

    function test_MintTestnetOnlyAdminCanCall() public {
        vm.chainId(97);
        // NOTE: alice == admin in this fixture (both 0xA11CE), so a distinct
        // non-admin address is required here or the call would succeed.
        address nonAdmin = address(0xB0B);
        vm.expectRevert(
            abi.encodeWithSelector(
                bytes4(keccak256("AccessControlUnauthorizedAccount(address,bytes32)")),
                nonAdmin,
                token.DEFAULT_ADMIN_ROLE()
            )
        );
        vm.prank(nonAdmin);
        token.mintTestnet(nonAdmin, 1e9);
    }

    function test_MintTestnetRespectsSupplyCap() public {
        vm.chainId(97);
        // Cap is 21B * 1e9. Mint the full remaining supply in one call.
        uint256 cap = token.MAX_SUPPLY();
        vm.prank(admin);
        token.mintTestnet(alice, cap);
        assertEq(token.totalSupply(), cap);

        vm.prank(admin);
        vm.expectRevert(
            abi.encodeWithSelector(QANTO.SupplyCapExceeded.selector, 1, 0)
        );
        token.mintTestnet(alice, 1);
    }

    function test_MintTestnetEmitsTestnetMintedEvent() public {
        vm.chainId(97);
        vm.prank(admin);
        vm.expectEmit(true, false, false, true);
        emit QANTO.TestnetMinted(alice, 1e9, 1e9);
        token.mintTestnet(alice, 1e9);
    }
}
