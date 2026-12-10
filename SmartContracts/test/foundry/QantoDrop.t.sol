// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {QantoDrop} from "../../contracts/QantoDrop.sol";
import {TestToken} from "./mocks/TestToken.sol";

/**
 * @notice Foundry tests for the Qanto airdrop drop contract.
 *
 * @dev The critical property is the DOUBLE-CLAIM defence. Claim state used to
 *      be keyed by the Merkle root, so an account that claimed under root R1
 *      could claim AGAIN under a new root R2 that still contained the same
 *      leaf. One root update by the owner was enough to let every previously
 *      claimed account take its allocation again and drain the drop.
 *
 *      These tests pin the fixed behaviour: a claim is once per ACCOUNT,
 *      regardless of how the root evolves.
 */
contract QantoDropTest is Test {
    QantoDrop internal drop;
    TestToken internal token;

    address internal owner = address(0xA11CE);
    address internal alice = address(0xA11CE);
    address internal bob = address(0xB0B);

    uint256 internal constant AMOUNT_ALICE = 100 ether;
    uint256 internal constant AMOUNT_BOB = 50 ether;

    function setUp() public {
        token = new TestToken("Qanto", "QANTO", 18);
        bytes32 rootA = _leaf(alice, AMOUNT_ALICE);
        drop = new QantoDrop(address(token), rootA);
        token.mint(address(drop), 10_000 ether);
    }

    function _leaf(address account, uint256 amount) internal pure returns (bytes32) {
        return keccak256(abi.encodePacked(account, amount));
    }

    function _siblingFor(address account, uint256 amount) internal view returns (bytes32[] memory proof) {
        bytes32 leafA = _leaf(alice, AMOUNT_ALICE);
        bytes32 leafB = _leaf(bob, AMOUNT_BOB);
        bytes32[] memory leaves = new bytes32[](2);
        leaves[0] = leafA;
        leaves[1] = leafB;
        // Sort the pair the way the Merkle root was built.
        if (leaves[0] > leaves[1]) {
            (leaves[0], leaves[1]) = (leaves[1], leaves[0]);
        }
        bytes32 target = _leaf(account, amount);
        bytes32[] memory sibling = new bytes32[](1);
        sibling[0] = leaves[0] == target ? leaves[1] : leaves[0];
        return sibling;
    }

    function _rootWithBoth() internal view returns (bytes32) {
        bytes32 leafA = _leaf(alice, AMOUNT_ALICE);
        bytes32 leafB = _leaf(bob, AMOUNT_BOB);
        bytes32[] memory leaves = new bytes32[](2);
        leaves[0] = leafA;
        leaves[1] = leafB;
        if (leaves[0] > leaves[1]) {
            (leaves[0], leaves[1]) = (leaves[1], leaves[0]);
        }
        return keccak256(abi.encodePacked(leaves[0], leaves[1]));
    }

    // ─── Normal claim ──────────────────────────────────────────────────────────

    function test_ClaimPaysTheAllocation() public {
        vm.prank(alice);
        drop.claim(AMOUNT_ALICE, new bytes32[](0));
        assertEq(token.balanceOf(alice), AMOUNT_ALICE);
        assertTrue(drop.hasClaimed(alice));
    }

    function test_SecondClaimByTheSameAccountIsRejected() public {
        vm.prank(alice);
        drop.claim(AMOUNT_ALICE, new bytes32[](0));

        vm.prank(alice);
        vm.expectRevert("QantoDrop: Airdrop already claimed.");
        drop.claim(AMOUNT_ALICE, new bytes32[](0));
    }

    // ─── The double-claim vulnerability ────────────────────────────────────────

    /**
     * @notice An account that claimed under one root must NOT be able to
     *         claim again after the owner publishes a new root that still
     *         contains the same leaf.
     */
    function test_CannotClaimTwiceAcrossRootUpdates() public {
        // Alice claims under the initial root R1.
        vm.prank(alice);
        drop.claim(AMOUNT_ALICE, new bytes32[](0));
        uint256 balanceAfterFirst = token.balanceOf(alice);
        assertEq(balanceAfterFirst, AMOUNT_ALICE);

        // The owner publishes R2, which still contains Alice's leaf.
        drop.updateMerkleRoot(_rootWithBoth());

        // The claim state must still show Alice as claimed.
        assertTrue(drop.hasClaimed(alice), "claim state must survive a root update");

        // Alice tries again under the new root.
        vm.prank(alice);
        vm.expectRevert("QantoDrop: Airdrop already claimed.");
        drop.claim(AMOUNT_ALICE, _siblingFor(alice, AMOUNT_ALICE));

        // Her balance must be unchanged.
        assertEq(token.balanceOf(alice), balanceAfterFirst, "no double claim may occur");
    }

    /**
     * @notice After a root update, an account that had NOT yet claimed must
     *         still be able to claim under the new root.
     */
    function test_NewRootStillAllowsUnclaimedAccounts() public {
        drop.updateMerkleRoot(_rootWithBoth());

        vm.prank(bob);
        drop.claim(AMOUNT_BOB, _siblingFor(bob, AMOUNT_BOB));

        assertEq(token.balanceOf(bob), AMOUNT_BOB);
        assertTrue(drop.hasClaimed(bob));
    }

    /**
     * @notice A root update must not let an account claim an amount it was
     *         never allocated.
     */
    function test_CannotClaimUnderTheWrongAmount() public {
        drop.updateMerkleRoot(_rootWithBoth());

        // Alice is allocated AMOUNT_ALICE, not AMOUNT_BOB.
        vm.prank(alice);
        vm.expectRevert("QantoDrop: Invalid proof.");
        drop.claim(AMOUNT_BOB, _siblingFor(alice, AMOUNT_ALICE));
    }

    function test_OwnerCanUpdateTheRoot() public {
        bytes32 newRoot = _rootWithBoth();
        drop.updateMerkleRoot(newRoot);
        assertEq(drop.merkleRoot(), newRoot);
    }

    function test_OnlyOwnerCanUpdateTheRoot() public {
        vm.prank(alice);
        vm.expectRevert();
        drop.updateMerkleRoot(_rootWithBoth());
    }

    function test_RootUpdateRejectsAnUnchangedRoot() public {
        bytes32 current = drop.merkleRoot();
        vm.expectRevert("QantoDrop: Root unchanged.");
        drop.updateMerkleRoot(current);
    }

    function test_RootUpdateRejectsTheZeroRoot() public {
        vm.expectRevert("QantoDrop: Empty root.");
        drop.updateMerkleRoot(bytes32(0));
    }
}
