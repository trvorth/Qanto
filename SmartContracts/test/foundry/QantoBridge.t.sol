// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test, Vm} from "forge-std/Test.sol";
import {QantoBridge} from "../../contracts/QantoBridge.sol";
import {MockToken} from "./mocks/MockToken.sol";

/**
 * @notice Foundry tests for the BSC-side Qanto bridge.
 *
 * @dev The critical assertions in this file are the CROSS-CHAIN WIRE
 *      invariants: the Rust relayer in
 *      `Protocol_Core/qanto-relayer/src/adapters/evm_rpc.rs` parses these
 *      events, and a mismatch on either side silently strands user funds.
 *      The relevant Rust expectations are:
 *
 *        - topic0 == keccak256("AssetLocked(address,address,uint256)")
 *        - exactly three topics; topics[1] = user, topics[2] = token
 *        - the amount word is exactly 32 bytes
 *        - amounts whose upper 16 bytes are non-zero are REJECTED (u128 bound)
 *
 *      If any of those change on the Rust side, these tests must change too,
 *      and vice versa. The relayer's own parsing code is the source of truth.
 */
contract QantoBridgeTest is Test {
    QantoBridge internal bridge;
    MockToken internal token;

    address internal admin = address(0xA11CE);
    address internal alice = address(0xA11CE);
    address internal bob = address(0xB0B);
    address internal outsider = address(0xBAD);

    // Deterministic committee keys. The committee ADDRESSES are derived from
    // these keys so that a signature actually recovers to a committee member.
    uint256 internal constant KEY1 = 0xC0FFEE01;
    uint256 internal constant KEY2 = 0xC0FFEE02;
    uint256 internal constant KEY3 = 0xC0FFEE03;
    uint256 internal constant KEY_OUTSIDER = 0xBADBAD01;

    address internal committee1;
    address internal committee2;
    address internal committee3;

    uint256 internal constant QANTO_CHAIN_ID = 1234;
    uint256 internal constant LOCK_AMOUNT = 1_000_000_000; // 1 QNTO at 9 decimals

    function setUp() public {
        committee1 = vm.addr(KEY1);
        committee2 = vm.addr(KEY2);
        committee3 = vm.addr(KEY3);

        address[] memory committee = new address[](3);
        committee[0] = committee1;
        committee[1] = committee2;
        committee[2] = committee3;

        bridge = new QantoBridge(admin, QANTO_CHAIN_ID, committee);
        token = new MockToken("Qanto", "QANTO", 9);
    }

    // ─── Helpers ──────────────────────────────────────────────────────────────

    function _sign(uint256 privateKey, bytes32 digest) internal pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(privateKey, digest);
        return abi.encodePacked(r, s, v);
    }

    function _committeeSignatures(bytes32 digest, uint256 count)
        internal
        view
        returns (bytes[] memory sigs)
    {
        sigs = new bytes[](count);
        for (uint256 i = 0; i < count; ++i) {
            sigs[i] = _sign(_committeeKey(i), digest);
        }
    }

    function _committeeKey(uint256 index) internal pure returns (uint256) {
        if (index == 0) return KEY1;
        if (index == 1) return KEY2;
        return KEY3;
    }

    function _lockSome(uint256 amount) internal {
        token.mint(alice, amount);
        vm.startPrank(alice);
        token.approve(address(bridge), amount);
        bridge.lock(address(token), amount, bob);
        vm.stopPrank();
    }

    // ─── Deployment and configuration ──────────────────────────────────────────

    function test_ConstructorSetsRolesAndCommittee() public {
        assertEq(bridge.sourceChainId(), QANTO_CHAIN_ID);
        assertEq(bridge.committeeSize(), 3);
        assertTrue(bridge.isCommitteeMember(committee1));
        assertTrue(bridge.isCommitteeMember(committee2));
        assertTrue(bridge.isCommitteeMember(committee3));
        assertTrue(bridge.hasRole(bridge.DEFAULT_ADMIN_ROLE(), admin));
        assertTrue(bridge.hasRole(bridge.BRIDGE_ROLE(), admin));
        assertTrue(bridge.hasRole(bridge.COMMITTEE_MANAGER_ROLE(), admin));
    }

    function test_ConstructorRejectsZeroAdmin() public {
        address[] memory committee = new address[](1);
        committee[0] = committee1;
        vm.expectRevert(QantoBridge.ZeroAddress.selector);
        new QantoBridge(address(0), QANTO_CHAIN_ID, committee);
    }

    function test_ConstructorRejectsEmptyCommittee() public {
        address[] memory committee = new address[](0);
        vm.expectRevert(QantoBridge.CommitteeEmpty.selector);
        new QantoBridge(admin, QANTO_CHAIN_ID, committee);
    }

    function test_ConstructorRejectsZeroChainId() public {
        address[] memory committee = new address[](1);
        committee[0] = committee1;
        vm.expectRevert(QantoBridge.ZeroAddress.selector);
        new QantoBridge(admin, 0, committee);
    }

    function test_ConstructorRejectsDuplicateCommitteeMember() public {
        address[] memory committee = new address[](2);
        committee[0] = committee1;
        committee[1] = committee1;
        vm.expectRevert(
            abi.encodeWithSelector(QantoBridge.DuplicateCommitteeSigner.selector, committee1)
        );
        new QantoBridge(admin, QANTO_CHAIN_ID, committee);
    }

    // ─── Wire format: the Rust relayer contract ───────────────────────────────

    /**
     * @notice The event topic MUST equal keccak256("AssetLocked(address,address,uint256)").
     * @dev This is the literal topic the Rust relayer filters on. If this
     *      changes, the relayer stops seeing locks entirely.
     */
    function test_AssetLockedTopicMatchesRelayerExpectation() public {
        // The expected value is the LITERAL topic the Rust relayer filters on,
        // not a value recomputed from the event name.
        //
        // This matters: `keccak256("AssetLocked(address,address,uint256)")`
        // would be recomputed from the same string that defines the event, so
        // renaming the event would rename both sides and the test would stay
        // green while production broke. The literal is the contract between
        // the Solidity contract and
        // Protocol_Core/qanto-relayer/src/adapters/evm_rpc.rs, which hardcodes
        // the same string.
        assertEq(
            bridge.assetLockedTopic(),
            bytes32(0xfc0e5343b8982ee4b13b0825e15a7dabfca91f426404884173ee48d3b06e1ab0),
            "relayer filters on this literal topic"
        );
    }

    /**
     * @notice The emitted log MUST have exactly three topics and a 32-byte amount.
     * @dev The relayer rejects any log whose topic count is not exactly three
     *      and decodes topics[1] as the user and topics[2] as the token.
     */
    function test_LockEmitsLogWithExactlyThreeTopicsAnd32ByteAmount() public {
        token.mint(alice, LOCK_AMOUNT);
        vm.startPrank(alice);
        token.approve(address(bridge), LOCK_AMOUNT);

        bytes32 topic0 = bridge.assetLockedTopic();
        vm.expectEmit(true, true, true, true, address(bridge));
        emit QantoBridge.AssetLocked(bob, address(token), LOCK_AMOUNT);
        bridge.lock(address(token), LOCK_AMOUNT, bob);
        vm.stopPrank();

        // Independently reconstruct the log the relayer will see.
        vm.recordLogs();
        token.mint(alice, LOCK_AMOUNT);
        vm.startPrank(alice);
        token.approve(address(bridge), LOCK_AMOUNT);
        bridge.lock(address(token), LOCK_AMOUNT, bob);
        vm.stopPrank();

        Vm.Log[] memory logs = vm.getRecordedLogs();
        bool found;
        for (uint256 i = 0; i < logs.length; ++i) {
            if (logs[i].emitter != address(bridge)) continue;
            if (logs[i].topics[0] != topic0) continue;

            found = true;
            assertEq(logs[i].topics.length, 3, "relayer requires exactly three topics");
            assertEq(address(uint160(uint256(logs[i].topics[1]))), bob, "topics[1] must be the user");
            assertEq(address(uint160(uint256(logs[i].topics[2]))), address(token), "topics[2] must be token");
            assertEq(logs[i].data.length, 32, "amount must be a single 32-byte word");
            assertEq(abi.decode(logs[i].data, (uint256)), LOCK_AMOUNT);
        }
        assertTrue(found, "no AssetLocked log emitted");
    }

    /**
     * @notice Amounts above `u128::MAX` MUST be rejected.
     * @dev The relayer parses the amount as a u128 and rejects any word whose
     *      upper 16 bytes are non-zero. A lock accepted here but dropped by
     *      the relayer would permanently strand the user's funds, so the
     *      contract enforces the identical bound.
     */
    function test_LockRejectsAmountAboveU128Max() public {
        uint256 tooBig = uint256(type(uint128).max) + 1;
        token.mint(alice, tooBig);
        vm.startPrank(alice);
        token.approve(address(bridge), tooBig);
        vm.expectRevert(
            abi.encodeWithSelector(
                QantoBridge.AmountExceedsMaximum.selector, tooBig, bridge.MAX_BRIDGE_AMOUNT()
            )
        );
        bridge.lock(address(token), tooBig, bob);
        vm.stopPrank();
    }

    function test_LockAcceptsExactlyU128Max() public {
        uint256 max = type(uint128).max;
        assertEq(bridge.MAX_BRIDGE_AMOUNT(), max);
        token.mint(alice, max);
        vm.startPrank(alice);
        token.approve(address(bridge), max);
        bridge.lock(address(token), max, bob);
        vm.stopPrank();
        assertEq(bridge.totalLocked(address(token)), max);
    }

    // ─── Locking semantics ────────────────────────────────────────────────────

    function test_LockTransfersCustodyAndUpdatesAccounting() public {
        _lockSome(LOCK_AMOUNT);

        assertEq(token.balanceOf(address(bridge)), LOCK_AMOUNT);
        assertEq(token.balanceOf(alice), 0);
        assertEq(bridge.totalLocked(address(token)), LOCK_AMOUNT);
    }

    function test_LockRejectsZeroAmount() public {
        vm.startPrank(alice);
        vm.expectRevert(QantoBridge.ZeroAmount.selector);
        bridge.lock(address(token), 0, bob);
        vm.stopPrank();
    }

    function test_LockRejectsZeroUser() public {
        token.mint(alice, LOCK_AMOUNT);
        vm.startPrank(alice);
        token.approve(address(bridge), LOCK_AMOUNT);
        vm.expectRevert(QantoBridge.ZeroAddress.selector);
        bridge.lock(address(token), LOCK_AMOUNT, address(0));
        vm.stopPrank();
    }

    function test_LockRejectsZeroToken() public {
        vm.startPrank(alice);
        vm.expectRevert(QantoBridge.ZeroAddress.selector);
        bridge.lock(address(0), LOCK_AMOUNT, bob);
        vm.stopPrank();
    }

    function test_LockRevertsWhenNotApproved() public {
        token.mint(alice, LOCK_AMOUNT);
        vm.startPrank(alice);
        vm.expectRevert();
        bridge.lock(address(token), LOCK_AMOUNT, bob);
        vm.stopPrank();
    }

    function test_NativeLockAndAccounting() public {
        vm.deal(alice, 10 ether);
        vm.prank(alice);
        bridge.lockNative{value: 1 ether}(1 ether, bob);

        assertEq(address(bridge).balance, 1 ether);
        assertEq(bridge.totalLocked(address(0)), 1 ether);
    }

    function test_NativeLockRejectsMismatchedValue() public {
        vm.deal(alice, 10 ether);
        // The declared amount (1 ether) does not match the value sent (2 ether).
        vm.expectRevert(
            abi.encodeWithSelector(QantoBridge.ReleaseAmountMismatch.selector, 1 ether, 2 ether)
        );
        vm.prank(alice);
        bridge.lockNative{value: 2 ether}(1 ether, bob);
    }

    // ─── Releases: committee authorization ────────────────────────────────────

    function test_ReleaseSucceedsWithThresholdSignatures() public {
        _lockSome(LOCK_AMOUNT);

        bytes32 sourceTxHash = keccak256("qanto-tx-1");
        bytes32 digest = bridge.releaseDigest(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1);
        bytes[] memory sigs = _committeeSignatures(digest, 3);

        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1, sigs);

        assertEq(token.balanceOf(bob), LOCK_AMOUNT);
        assertEq(bridge.totalLocked(address(token)), 0);
    }

    function test_ReleaseRevertsBelowThreshold() public {
        _lockSome(LOCK_AMOUNT);

        bytes32 sourceTxHash = keccak256("qanto-tx-2");
        bytes32 digest = bridge.releaseDigest(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1);
        bytes[] memory sigs = _committeeSignatures(digest, 2);

        vm.expectRevert(
            abi.encodeWithSelector(QantoBridge.InsufficientCommitteeSignatures.selector, 2, 3)
        );
        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1, sigs);
    }

    function test_ReleaseRejectsNonCommitteeSigner() public {
        _lockSome(LOCK_AMOUNT);

        bytes32 sourceTxHash = keccak256("qanto-tx-3");
        bytes32 digest = bridge.releaseDigest(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1);

        bytes[] memory sigs = new bytes[](3);
        sigs[0] = _sign(KEY1, digest);
        sigs[1] = _sign(KEY2, digest);
        sigs[2] = _sign(KEY_OUTSIDER, digest); // outsider

        vm.expectRevert(
            abi.encodeWithSelector(
                QantoBridge.UnknownCommitteeMember.selector, vm.addr(KEY_OUTSIDER)
            )
        );
        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1, sigs);
    }

    /**
     * @notice One committee member may not satisfy the quorum twice.
     */
    function test_ReleaseRejectsDuplicateSigner() public {
        _lockSome(LOCK_AMOUNT);

        bytes32 sourceTxHash = keccak256("qanto-tx-4");
        bytes32 digest = bridge.releaseDigest(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1);

        bytes[] memory sigs = new bytes[](3);
        sigs[0] = _sign(KEY1, digest);
        sigs[1] = _sign(KEY1, digest); // same member twice
        sigs[2] = _sign(KEY2, digest);

        vm.expectRevert(
            abi.encodeWithSelector(QantoBridge.DuplicateCommitteeSigner.selector, committee1)
        );
        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1, sigs);
    }

    /**
     * @notice A signature for a DIFFERENT claim must not authorize this one.
     */
    function test_ReleaseRejectsSignatureForDifferentAmount() public {
        _lockSome(LOCK_AMOUNT);

        bytes32 sourceTxHash = keccak256("qanto-tx-5");
        bytes32 wrongDigest =
            bridge.releaseDigest(address(token), bob, LOCK_AMOUNT + 1, sourceTxHash, 1);
        bytes[] memory sigs = _committeeSignatures(wrongDigest, 3);

        vm.expectRevert();
        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1, sigs);
    }

    /**
     * @notice A signature for a DIFFERENT recipient must not authorize this one.
     */
    function test_ReleaseRejectsSignatureForDifferentRecipient() public {
        _lockSome(LOCK_AMOUNT);

        bytes32 sourceTxHash = keccak256("qanto-tx-6");
        bytes32 wrongDigest =
            bridge.releaseDigest(address(token), outsider, LOCK_AMOUNT, sourceTxHash, 1);
        bytes[] memory sigs = _committeeSignatures(wrongDigest, 3);

        vm.expectRevert();
        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1, sigs);
    }

    function test_ReleaseRejectsMalformedSignature() public {
        _lockSome(LOCK_AMOUNT);

        bytes32 sourceTxHash = keccak256("qanto-tx-7");
        bytes32 digest = bridge.releaseDigest(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1);

        bytes[] memory sigs = new bytes[](3);
        sigs[0] = _sign(KEY1, digest);
        sigs[1] = _sign(KEY2, digest);
        sigs[2] = hex"1234"; // malformed length

        vm.expectRevert(QantoBridge.InvalidSignature.selector);
        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1, sigs);
    }

    // ─── Replay protection ────────────────────────────────────────────────────

    function test_ReleaseCannotBeReplayed() public {
        _lockSome(LOCK_AMOUNT * 2);

        bytes32 sourceTxHash = keccak256("qanto-tx-8");
        bytes32 digest = bridge.releaseDigest(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1);
        bytes[] memory sigs = _committeeSignatures(digest, 3);

        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1, sigs);

        vm.expectRevert(
            abi.encodeWithSelector(QantoBridge.ReplayDetected.selector, sourceTxHash, 1)
        );
        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1, sigs);
    }

    function test_ReleaseWithDifferentNonceIsNotAReplay() public {
        _lockSome(LOCK_AMOUNT * 2);

        bytes32 sourceTxHash = keccak256("qanto-tx-9");
        bytes32 digest1 = bridge.releaseDigest(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1);
        bytes32 digest2 = bridge.releaseDigest(address(token), bob, LOCK_AMOUNT, sourceTxHash, 2);

        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1, _committeeSignatures(digest1, 3));
        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 2, _committeeSignatures(digest2, 3));

        assertEq(token.balanceOf(bob), LOCK_AMOUNT * 2);
    }

    // ─── Solvency ─────────────────────────────────────────────────────────────

    function test_ReleaseCannotExceedLockedBalance() public {
        _lockSome(LOCK_AMOUNT);

        bytes32 sourceTxHash = keccak256("qanto-tx-10");
        uint256 tooMuch = LOCK_AMOUNT * 2;
        bytes32 digest = bridge.releaseDigest(address(token), bob, tooMuch, sourceTxHash, 1);
        bytes[] memory sigs = _committeeSignatures(digest, 3);

        vm.expectRevert(
            abi.encodeWithSelector(
                QantoBridge.InsufficientLockedBalance.selector, address(token), tooMuch, LOCK_AMOUNT
            )
        );
        bridge.release(address(token), bob, tooMuch, sourceTxHash, 1, sigs);
    }

    // ─── Pause ────────────────────────────────────────────────────────────────

    function test_PauseBlocksLockAndRelease() public {
        _lockSome(LOCK_AMOUNT);

        vm.prank(admin);
        bridge.pause();

        token.mint(alice, LOCK_AMOUNT);
        vm.startPrank(alice);
        token.approve(address(bridge), LOCK_AMOUNT);
        vm.expectRevert();
        bridge.lock(address(token), LOCK_AMOUNT, bob);
        vm.stopPrank();

        bytes32 sourceTxHash = keccak256("qanto-tx-11");
        bytes32 digest = bridge.releaseDigest(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1);
        bytes[] memory sigs = _committeeSignatures(digest, 3);

        vm.expectRevert();
        bridge.release(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1, sigs);
    }

    function test_OnlyBridgeRoleCanPause() public {
        vm.expectRevert(
            abi.encodeWithSelector(
                bytes4(keccak256("AccessControlUnauthorizedAccount(address,bytes32)")),
                outsider,
                bridge.BRIDGE_ROLE()
            )
        );
        vm.prank(outsider);
        bridge.pause();
    }

    // ─── Committee management ─────────────────────────────────────────────────

    function test_AddAndRemoveCommitteeMember() public {
        vm.prank(admin);
        bridge.addCommitteeMember(outsider);
        assertTrue(bridge.isCommitteeMember(outsider));
        assertEq(bridge.committeeSize(), 4);

        vm.prank(admin);
        bridge.removeCommitteeMember(outsider);
        assertFalse(bridge.isCommitteeMember(outsider));
        assertEq(bridge.committeeSize(), 3);
    }

    function test_RemoveCommitteeMemberRejectsUnknown() public {
        vm.prank(admin);
        vm.expectRevert(
            abi.encodeWithSelector(QantoBridge.UnknownCommitteeMember.selector, outsider)
        );
        bridge.removeCommitteeMember(outsider);
    }

    /**
     * @notice The committee may never shrink below the release threshold.
     * @dev With fewer members than the threshold, no release could ever be
     *      authorized and every locked asset would be stranded forever.
     */
    function test_CannotRemoveCommitteeBelowThreshold() public {
        // Start with four members so one removal is legal and the second is not.
        vm.prank(admin);
        bridge.addCommitteeMember(outsider);
        assertEq(bridge.committeeSize(), 4);

        vm.prank(admin);
        bridge.removeCommitteeMember(outsider);
        assertEq(bridge.committeeSize(), 3);

        // Now at exactly the threshold: a further removal must be refused.
        vm.prank(admin);
        vm.expectRevert(QantoBridge.CommitteeEmpty.selector);
        bridge.removeCommitteeMember(committee3);
    }

    function test_AddCommitteeMemberRejectsDuplicate() public {
        vm.prank(admin);
        vm.expectRevert(
            abi.encodeWithSelector(QantoBridge.DuplicateCommitteeSigner.selector, committee1)
        );
        bridge.addCommitteeMember(committee1);
    }

    function test_AddCommitteeMemberRejectsContract() public {
        vm.prank(admin);
        vm.expectRevert(QantoBridge.NotAContract.selector);
        bridge.addCommitteeMember(address(token));
    }

    function test_OnlyCommitteeManagerCanAddMembers() public {
        vm.expectRevert(
            abi.encodeWithSelector(
                bytes4(keccak256("AccessControlUnauthorizedAccount(address,bytes32)")),
                outsider,
                bridge.COMMITTEE_MANAGER_ROLE()
            )
        );
        vm.prank(outsider);
        bridge.addCommitteeMember(outsider);
    }

    // ─── Digest domain separation ─────────────────────────────────────────────

    /**
     * @notice The release digest must be bound to this contract and chain.
     * @dev A digest produced for a different deployment must differ, so a
     *      committee signature cannot be lifted onto another bridge instance.
     */
    function test_ReleaseDigestIsDomainSeparated() public {
        bytes32 sourceTxHash = keccak256("qanto-tx-12");
        bytes32 digest = bridge.releaseDigest(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1);

        address[] memory committee = new address[](1);
        committee[0] = committee1;
        QantoBridge other = new QantoBridge(admin, QANTO_CHAIN_ID, committee);

        bytes32 otherDigest = other.releaseDigest(address(token), bob, LOCK_AMOUNT, sourceTxHash, 1);
        assertTrue(digest != otherDigest, "digest must not be reusable across deployments");
    }
}
