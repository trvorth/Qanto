// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test, Vm} from "forge-std/Test.sol";
import {IGovernor} from "@openzeppelin/contracts/governance/IGovernor.sol";
import {TimelockController} from "@openzeppelin/contracts/governance/TimelockController.sol";
import {IAccessControl} from "@openzeppelin/contracts/access/IAccessControl.sol";
import {QantoGovernor} from "../../contracts/QantoGovernor.sol";
import {QantoTimelock} from "../../contracts/QantoTimelock.sol";
import {MockVotesToken} from "./mocks/MockVotesToken.sol";
import {GovernanceTargetMock} from "./mocks/GovernanceTargetMock.sol";

/**
 * @notice Foundry tests for the on-chain governance stack (QCP-023).
 *
 * @dev These tests pin the "defined vs enforced" gap for QantoGovernor +
 *      QantoTimelock against Docs/protocol_changes/QCP-023_Onchain_Governance.md:
 *
 *        - §3.3      proposal lifecycle (propose / cast_vote / queue / execute / cancel)
 *        - §4.1-4.2  voting power is the SNAPSHOT balance, not the live balance
 *        - §5.4      quorum = total_supply_at_snapshot × numerator/denominator = 1/10
 *        - §6.1-6.2  timelock: only the governor proposes, delay enforced, cancel
 *        - §11       voting_delay 1000 blocks, voting_period 2000 blocks,
 *                    proposal_threshold 10,000 QNTO, quorum 10%
 *
 *      Unit conventions, both coming from the repo itself:
 *        - The Governor's clock is the BLOCK NUMBER (OZ ERC-6372 default
 *          "blocknumber" mode), so voting_delay/voting_period are in blocks and
 *          tests advance them with vm.roll. The vote SNAPSHOT is
 *          `proposeBlock + votingDelay` (OZ v5 semantics), i.e. the block
 *          voting starts.
 *        - The TimelockController clock is the TIMESTAMP, so the timelock
 *          delay is advanced with vm.warp. QCP-023 §6.2 states the production
 *          delay in blocks (2,880); OZ's timelock is inherently timestamp
 *          based, so the deployment must pass the seconds-equivalent. Tests
 *          use a small constant and warp past it.
 */
contract QantoGovernorTest is Test {
    QantoGovernor internal governor;
    QantoTimelock internal timelock;
    MockVotesToken internal token;
    GovernanceTargetMock internal target;

    address internal proposer = makeAddr("proposer");
    address internal belowThresholdProposer = makeAddr("belowProposer");
    address internal voterFor1 = makeAddr("voterFor1");
    address internal voterFor2 = makeAddr("voterFor2");
    address internal voterAgainst = makeAddr("voterAgainst");
    address internal voterQuorumOnly = makeAddr("voterQuorumOnly");
    address internal outsider = makeAddr("outsider");
    address internal vault = makeAddr("vault");

    // QNTO uses 9 decimals everywhere (QANTO.sol, foundry.toml).
    uint256 internal constant QNTO = 1e9;

    // QCP-023 §11 (blocks for delay/period; QNTO for the threshold).
    uint256 internal constant VOTING_DELAY = 1_000;
    uint256 internal constant VOTING_PERIOD = 2_000;
    uint256 internal constant PROPOSAL_THRESHOLD = 10_000 * QNTO;

    // Fixed total supply so the §5.4 quorum is a clean 10% of what was minted.
    uint256 internal constant TOTAL_SUPPLY = 1_000_000 * QNTO;
    uint256 internal constant EXPECTED_QUORUM = 100_000 * QNTO;

    // §6.2 production value is 2,880 blocks (~48h); OZ's timelock runs on
    // timestamps, so tests use a short delay and vm.warp past it. The
    // production seconds-equivalent is a deployment decision (see report).
    uint256 internal constant TIMELOCK_DELAY = 60;

    function setUp() public {
        token = new MockVotesToken();
        target = new GovernanceTargetMock();

        token.mint(proposer, PROPOSAL_THRESHOLD);
        token.mint(belowThresholdProposer, PROPOSAL_THRESHOLD - 1);
        token.mint(voterFor1, 150_000 * QNTO);
        token.mint(voterFor2, 100_000 * QNTO);
        token.mint(voterAgainst, 150_000 * QNTO);
        token.mint(voterQuorumOnly, 50_000 * QNTO);
        // Top up to exactly TOTAL_SUPPLY so the §5.4 quorum is a clean 10%.
        token.mint(vault, TOTAL_SUPPLY - token.totalSupply());

        // §4.1/§5.1: undelegated balances carry no voting power. Every holder
        // self-delegates so its balance is tracked by the checkpoints.
        address[7] memory holders = [
            proposer,
            belowThresholdProposer,
            voterFor1,
            voterFor2,
            voterAgainst,
            voterQuorumOnly,
            vault
        ];
        for (uint256 i = 0; i < holders.length; ++i) {
            vm.prank(holders[i]);
            token.delegate(holders[i]);
        }

        // §3.1/§6.1: the governor is the ONLY timelock proposer and executor.
        // The optional admin exists only to wire these roles at deploy time and
        // must be renounced in production (OZ docs); tests keep it to grant.
        address[] memory noProposers = new address[](0);
        address[] memory noExecutors = new address[](0);
        timelock = new QantoTimelock(TIMELOCK_DELAY, noProposers, noExecutors, address(this));
        governor = new QantoGovernor(token, timelock);
        timelock.grantRole(timelock.PROPOSER_ROLE(), address(governor));
        timelock.grantRole(timelock.EXECUTOR_ROLE(), address(governor));
        timelock.grantRole(timelock.CANCELLER_ROLE(), address(governor));
    }

    // ─── Helpers ──────────────────────────────────────────────────────────────

    struct ProposalArgs {
        address[] targets;
        uint256[] values;
        bytes[] calldatas;
        string description;
    }

    function _setCountArgs() internal view returns (ProposalArgs memory args) {
        args.targets = new address[](1);
        args.targets[0] = address(target);
        args.values = new uint256[](1);
        args.values[0] = 0;
        args.calldatas = new bytes[](1);
        args.calldatas[0] = abi.encodeCall(GovernanceTargetMock.setCount, (42));
        args.description = "QCP-023 e2e: set target count to 42";
    }

    /// @dev Proposes `setCount(42)` from `caller`. Rolls one block first: OZ
    ///      checks the proposer's power at `clock() - 1`, so a same-block
    ///      delegation would not count.
    function _proposeSetCount(address caller) internal returns (uint256 proposalId) {
        ProposalArgs memory args = _setCountArgs();
        vm.roll(block.number + 1);
        vm.prank(caller);
        proposalId = governor.propose(args.targets, args.values, args.calldatas, args.description);
    }

    function _voteFor(uint256 proposalId, address voter) internal returns (uint256 weight) {
        vm.prank(voter);
        weight = governor.castVote(proposalId, 1); // 1 = VoteType.For
    }

    function _voteAgainst(uint256 proposalId, address voter) internal {
        vm.prank(voter);
        governor.castVote(proposalId, 0); // 0 = VoteType.Against
    }

    /// @dev Queues `setCount(42)` and returns the timelock operation id parsed
    ///      from the CallScheduled event (ids are internal to the governor).
    function _queueSetCountCaptureOpId(uint256 proposalId, address caller) internal returns (bytes32 operationId) {
        ProposalArgs memory args = _setCountArgs();
        vm.recordLogs();
        vm.prank(caller);
        governor.queue(args.targets, args.values, args.calldatas, keccak256(bytes(args.description)));
        Vm.Log[] memory logs = vm.getRecordedLogs();
        for (uint256 i = 0; i < logs.length; ++i) {
            if (logs[i].topics[0] == TimelockController.CallScheduled.selector) {
                operationId = logs[i].topics[1];
                break;
            }
        }
        assertTrue(operationId != bytes32(0), "queue must emit CallScheduled");
    }

    function _executeSetCount(address caller) internal {
        ProposalArgs memory args = _setCountArgs();
        vm.prank(caller);
        governor.execute(args.targets, args.values, args.calldatas, keccak256(bytes(args.description)));
    }

    /// @dev Drives a proposal from Succeeded through queue into the timelock.
    ///      Returns the proposal id, the queue timestamp and the operation id.
    function _reachQueuedProposal(address forVoter)
        internal
        returns (uint256 proposalId, uint256 queueTime, bytes32 operationId)
    {
        proposalId = _proposeSetCount(proposer);
        uint256 snapshot = governor.proposalSnapshot(proposalId);
        vm.roll(snapshot + 1); // voting window is [snapshot, snapshot + period)
        _voteFor(proposalId, forVoter);
        vm.roll(governor.proposalDeadline(proposalId) + 1);
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Succeeded));
        operationId = _queueSetCountCaptureOpId(proposalId, outsider);
        queueTime = block.timestamp;
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Queued));
        assertTrue(timelock.isOperationPending(operationId));
    }

    // ─── §11 / §5.4 parameter table (the defined-vs-enforced pin) ─────────────

    function test_ConstructorEnforcesQcp023Section11ParameterTable() public {
        vm.roll(block.number + 1); // need a settled past block for quorum lookups

        assertEq(governor.votingDelay(), VOTING_DELAY, "voting_delay must be 1000 blocks (S11)");
        assertEq(governor.votingPeriod(), VOTING_PERIOD, "voting_period must be 2000 blocks (S11)");
        assertEq(governor.proposalThreshold(), PROPOSAL_THRESHOLD, "threshold must be 10000 QNTO (S11)");
        assertEq(governor.name(), "Qanto DAO");
        assertEq(address(governor.timelock()), address(timelock));
        // §5.4: quorum at a timepoint = total supply there × 1/10.
        assertEq(governor.quorum(1), token.getPastTotalSupply(1) / 10, "quorum must be 1/10 of supply (S5.4)");
        assertEq(governor.quorum(1), EXPECTED_QUORUM, "quorum must be 10% of the fixed supply");
        // The clock is block-based so §11's block units are real units.
        assertEq(governor.clock(), block.number);
        assertEq(governor.CLOCK_MODE(), "mode=blocknumber&from=default");
    }

    function test_TimelockDeploymentWiringMatchesQcp023Section6() public {
        // §6.1: only the governor may queue and execute; delay is set.
        assertTrue(timelock.hasRole(timelock.PROPOSER_ROLE(), address(governor)));
        assertTrue(timelock.hasRole(timelock.EXECUTOR_ROLE(), address(governor)));
        assertTrue(timelock.hasRole(timelock.CANCELLER_ROLE(), address(governor)));
        assertEq(timelock.getMinDelay(), TIMELOCK_DELAY);
        assertFalse(timelock.hasRole(timelock.EXECUTOR_ROLE(), address(0)), "executor role must not be open");
        assertFalse(timelock.hasRole(timelock.PROPOSER_ROLE(), outsider));
    }

    // ─── §3.3 (a) proposal threshold ──────────────────────────────────────────

    function test_ProposeAboveThresholdSucceeds() public {
        uint256 proposalId = _proposeSetCount(proposer);
        assertTrue(proposalId != 0);
        // Snapshot sits voting_delay blocks ahead: the proposal is Pending.
        assertEq(governor.proposalSnapshot(proposalId), block.number + VOTING_DELAY);
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Pending));
    }

    function test_ProposeBelowThresholdReverts() public {
        ProposalArgs memory args = _setCountArgs();
        vm.roll(block.number + 1);
        vm.prank(belowThresholdProposer);
        vm.expectRevert(
            abi.encodeWithSelector(
                IGovernor.GovernorInsufficientProposerVotes.selector,
                belowThresholdProposer,
                PROPOSAL_THRESHOLD - 1,
                PROPOSAL_THRESHOLD
            )
        );
        governor.propose(args.targets, args.values, args.calldatas, args.description);
    }

    // ─── §4.1/§4.2 (b) snapshot weighting ─────────────────────────────────────

    function test_VoteWeightUsesSnapshotNotLiveBalance() public {
        uint256 proposalId = _proposeSetCount(proposer);
        uint256 snapshot = governor.proposalSnapshot(proposalId);

        // Voting opens one block after the snapshot has been reached.
        vm.roll(snapshot + 1);
        // Tokens leave the voter AFTER the snapshot but BEFORE the vote: the
        // flash-loan defense must keep the snapshot weight (§4.1). Hoist the
        // balance read: an external call after vm.prank would consume it.
        uint256 voterBalance = token.balanceOf(voterFor1);
        vm.prank(voterFor1);
        token.transfer(vault, voterBalance);
        assertEq(token.balanceOf(voterFor1), 0, "live balance must be gone");
        assertEq(token.getPastVotes(voterFor1, snapshot), 150_000 * QNTO, "snapshot power must persist");

        uint256 weight = _voteFor(proposalId, voterFor1);
        assertEq(weight, 150_000 * QNTO, "vote must carry snapshot power, not live balance");
        (, uint256 forVotes,) = governor.proposalVotes(proposalId);
        assertEq(forVotes, 150_000 * QNTO);
    }

    function test_VoteWeightIsZeroIfTokensLeaveBeforeSnapshot() public {
        uint256 proposalId = _proposeSetCount(proposer);
        uint256 snapshot = governor.proposalSnapshot(proposalId);

        // Tokens leave BEFORE the snapshot: no power at the snapshot, so the
        // vote must carry zero weight no matter when it is cast. (Hoisted
        // balance read so the vm.prank is not consumed by a getter call.)
        vm.roll(block.number + 1);
        uint256 voterBalance = token.balanceOf(voterFor1);
        vm.prank(voterFor1);
        token.transfer(vault, voterBalance);
        vm.roll(snapshot + 1);
        assertEq(token.getPastVotes(voterFor1, snapshot), 0, "no power at snapshot");

        uint256 weight = _voteFor(proposalId, voterFor1);
        assertEq(weight, 0, "a balance that was never snapshotted must not vote");
        (, uint256 forVotes,) = governor.proposalVotes(proposalId);
        assertEq(forVotes, 0);
    }

    function test_DoubleVotingReverts() public {
        uint256 proposalId = _proposeSetCount(proposer);
        vm.roll(governor.proposalSnapshot(proposalId) + 1);
        _voteFor(proposalId, voterFor1);
        vm.prank(voterFor1);
        vm.expectRevert(abi.encodeWithSelector(IGovernor.GovernorAlreadyCastVote.selector, voterFor1));
        governor.castVote(proposalId, 1);
    }

    // ─── §3.2.2/§11 (c) voting period bound ───────────────────────────────────

    function test_VoteAfterVotingPeriodReverts() public {
        uint256 proposalId = _proposeSetCount(proposer);
        uint256 snapshot = governor.proposalSnapshot(proposalId);
        uint256 deadline = governor.proposalDeadline(proposalId);
        assertEq(deadline, snapshot + VOTING_PERIOD, "deadline = snapshot + 2000 blocks (S11)");

        // Boundary: the deadline block itself is still inside the window.
        vm.roll(deadline);
        _voteFor(proposalId, voterFor2);

        // One block past the deadline the window is closed.
        vm.roll(deadline + 1);
        vm.prank(voterFor1);
        vm.expectRevert(
            abi.encodeWithSelector(
                IGovernor.GovernorUnexpectedProposalState.selector,
                proposalId,
                IGovernor.ProposalState.Succeeded,
                bytes32(uint256(0x02)) // only Active ballots are accepted
            )
        );
        governor.castVote(proposalId, 1);
    }

    // ─── §5.3/§5.4 (d) quorum enforcement ─────────────────────────────────────

    function test_ProposalFailingQuorumCannotBeQueued() public {
        uint256 proposalId = _proposeSetCount(proposer);
        uint256 snapshot = governor.proposalSnapshot(proposalId);

        vm.roll(snapshot + 1);
        // Pin §5.4 exactly: quorum at the snapshot is 1/10 of the supply.
        assertEq(governor.quorum(snapshot), token.getPastTotalSupply(snapshot) / 10);
        assertEq(governor.quorum(snapshot), EXPECTED_QUORUM);
        // 50,000 QNTO for: majority (0 against) but under the 100,000 quorum.
        uint256 weight = _voteFor(proposalId, voterQuorumOnly);
        assertEq(weight, 50_000 * QNTO);
        assertTrue(50_000 * QNTO < governor.quorum(snapshot), "precondition: forVotes < quorum");

        vm.roll(governor.proposalDeadline(proposalId) + 1);
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Defeated));

        ProposalArgs memory args = _setCountArgs();
        vm.expectRevert(
            abi.encodeWithSelector(
                IGovernor.GovernorUnexpectedProposalState.selector,
                proposalId,
                IGovernor.ProposalState.Defeated,
                bytes32(uint256(0x10)) // queue requires Succeeded
            )
        );
        governor.queue(args.targets, args.values, args.calldatas, keccak256(bytes(args.description)));
    }

    // ─── §5.5 (e) a losing proposal cannot be queued ──────────────────────────

    function test_LosingProposalCannotBeQueued() public {
        uint256 proposalId = _proposeSetCount(proposer);
        uint256 snapshot = governor.proposalSnapshot(proposalId);

        vm.roll(snapshot + 1);
        // For reaches quorum exactly, but against outweighs it: the §5.5
        // simple-majority fails even though quorum is met.
        _voteFor(proposalId, voterFor2);
        _voteAgainst(proposalId, voterAgainst);

        vm.roll(governor.proposalDeadline(proposalId) + 1);
        (, uint256 forVotes,) = governor.proposalVotes(proposalId);
        assertEq(forVotes, 100_000 * QNTO, "sanity: for votes = quorum exactly");
        assertTrue(forVotes < 150_000 * QNTO, "against must outweigh for");
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Defeated));

        ProposalArgs memory args = _setCountArgs();
        vm.expectRevert(
            abi.encodeWithSelector(
                IGovernor.GovernorUnexpectedProposalState.selector,
                proposalId,
                IGovernor.ProposalState.Defeated,
                bytes32(uint256(0x10)) // queue requires Succeeded
            )
        );
        governor.queue(args.targets, args.values, args.calldatas, keccak256(bytes(args.description)));
    }

    // ─── §6.3 (f) happy path end-to-end ───────────────────────────────────────

    function test_HappyPathProposeVoteQueueTimelockExecuteChangesTargetState() public {
        (uint256 proposalId, uint256 queueTime, bytes32 operationId) = _reachQueuedProposal(voterFor1);
        assertEq(
            governor.proposalEta(proposalId),
            queueTime + TIMELOCK_DELAY,
            "eta = queue time + timelock delay (S6.2)"
        );

        // Wait out the timelock, then ANYONE may trigger execution (§6.3).
        vm.warp(queueTime + TIMELOCK_DELAY);
        _executeSetCount(outsider);

        // The target's state actually changed, and through the timelock (§6.1).
        assertEq(target.count(), 42);
        assertEq(target.lastCaller(), address(timelock), "execution must flow through the timelock");
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Executed));
        assertTrue(timelock.isOperationDone(operationId), "the timelock operation must be done");

        // Re-execution is impossible.
        vm.expectRevert(
            abi.encodeWithSelector(
                IGovernor.GovernorUnexpectedProposalState.selector,
                proposalId,
                IGovernor.ProposalState.Executed,
                bytes32(uint256(0x30)) // execute requires Succeeded | Queued
            )
        );
        _executeSetCount(outsider);
    }

    // ─── §6.2 (g) delay enforcement ───────────────────────────────────────────

    function test_ExecuteBeforeTimelockDelayElapsesReverts() public {
        (uint256 proposalId, , bytes32 operationId) = _reachQueuedProposal(voterFor1);

        // Same timestamp as the queue: the operation is Waiting, not Ready.
        // expectedStates = bitmap with only OperationState.Ready (bit 2) set.
        vm.expectRevert(
            abi.encodeWithSelector(
                TimelockController.TimelockUnexpectedOperationState.selector, operationId, bytes32(uint256(4))
            )
        );
        _executeSetCount(outsider);
        assertEq(target.count(), 0, "nothing may execute before the delay elapses");
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Queued));
    }

    function test_ExecuteWithoutQueueingReverts() public {
        uint256 proposalId = _proposeSetCount(proposer);
        uint256 snapshot = governor.proposalSnapshot(proposalId);
        vm.roll(snapshot + 1);
        _voteFor(proposalId, voterFor1);
        vm.roll(governor.proposalDeadline(proposalId) + 1);
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Succeeded));

        // A Succeeded-but-unqueued proposal has no timelock operation: the
        // execution path cannot bypass the queue (§6.1). Reproduce the exact
        // operation id the timelock would compute (salt = governor ^ descHash,
        // see GovernorTimelockControl._timelockSalt).
        ProposalArgs memory args = _setCountArgs();
        bytes32 descriptionHash = keccak256(bytes(args.description));
        bytes32 salt = bytes20(address(governor)) ^ descriptionHash;
        bytes32 unqueuedOpId = timelock.hashOperationBatch(args.targets, args.values, args.calldatas, bytes32(0), salt);
        vm.expectRevert(
            abi.encodeWithSelector(
                TimelockController.TimelockUnexpectedOperationState.selector, unqueuedOpId, bytes32(uint256(4))
            )
        );
        _executeSetCount(outsider);
        assertEq(target.count(), 0);
    }

    // ─── §6.1/§6.4 (h) timelock access control ────────────────────────────────

    function test_NonGovernorCallsToTimelockRevert() public {
        ProposalArgs memory args = _setCountArgs();
        // Hoist the role constants: a getter call after vm.prank would consume
        // the single-call prank.
        bytes32 proposerRole = timelock.PROPOSER_ROLE();
        bytes32 executorRole = timelock.EXECUTOR_ROLE();
        bytes32 cancellerRole = timelock.CANCELLER_ROLE();

        // Queue: caller needs PROPOSER_ROLE, which only the governor holds.
        vm.prank(outsider);
        vm.expectRevert(
            abi.encodeWithSelector(IAccessControl.AccessControlUnauthorizedAccount.selector, outsider, proposerRole)
        );
        timelock.schedule(args.targets[0], args.values[0], args.calldatas[0], bytes32(0), bytes32(0), TIMELOCK_DELAY);

        // Execute: EXECUTOR_ROLE is held by the governor and is not open.
        vm.prank(outsider);
        vm.expectRevert(
            abi.encodeWithSelector(IAccessControl.AccessControlUnauthorizedAccount.selector, outsider, executorRole)
        );
        timelock.executeBatch(args.targets, args.values, args.calldatas, bytes32(0), bytes32(0));

        // Cancel: CANCELLER_ROLE is likewise restricted (§6.1/§6.4).
        vm.prank(outsider);
        vm.expectRevert(
            abi.encodeWithSelector(IAccessControl.AccessControlUnauthorizedAccount.selector, outsider, cancellerRole)
        );
        timelock.cancel(bytes32(0));
    }

    // ─── §3.3/§6.4 (i) cancel paths ───────────────────────────────────────────
    // NOTE on OZ v5.6 semantics: Governor._validateCancel allows ONLY the
    // proposer and ONLY while the proposal is Pending (§3.3's "proposer or
    // governance only" is narrower here; the emergency path lives at the
    // timelock's CANCELLER_ROLE, exercised in the test below).

    function test_ProposerCanCancelPendingProposal() public {
        uint256 proposalId = _proposeSetCount(proposer);
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Pending));

        ProposalArgs memory args = _setCountArgs();
        vm.prank(proposer);
        governor.cancel(args.targets, args.values, args.calldatas, keccak256(bytes(args.description)));
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Canceled));

        // A canceled proposal cannot be canceled again: _validateCancel no
        // longer sees a Pending state.
        vm.prank(proposer);
        vm.expectRevert(
            abi.encodeWithSelector(IGovernor.GovernorUnableToCancel.selector, proposalId, proposer)
        );
        governor.cancel(args.targets, args.values, args.calldatas, keccak256(bytes(args.description)));
    }

    function test_NonProposerCannotCancel() public {
        uint256 proposalId = _proposeSetCount(proposer);

        ProposalArgs memory args = _setCountArgs();
        vm.prank(outsider);
        vm.expectRevert(
            abi.encodeWithSelector(IGovernor.GovernorUnableToCancel.selector, proposalId, outsider)
        );
        governor.cancel(args.targets, args.values, args.calldatas, keccak256(bytes(args.description)));
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Pending));
    }

    function test_TimelockEmergencyCancelKillsQueuedProposal() public {
        (uint256 proposalId, , bytes32 operationId) = _reachQueuedProposal(voterFor1);
        bytes32 cancellerRole = timelock.CANCELLER_ROLE();

        // §6.4: cancel is restricted; a non-canceller cannot do it.
        vm.prank(outsider);
        vm.expectRevert(
            abi.encodeWithSelector(IAccessControl.AccessControlUnauthorizedAccount.selector, outsider, cancellerRole)
        );
        timelock.cancel(operationId);

        // The governor holds CANCELLER_ROLE and kills the operation.
        vm.prank(address(governor));
        timelock.cancel(operationId);
        assertFalse(timelock.isOperationPending(operationId));

        // The governor reflects the kill: the proposal can never execute.
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Canceled));
        vm.warp(block.timestamp + TIMELOCK_DELAY);
        vm.expectRevert(
            abi.encodeWithSelector(
                IGovernor.GovernorUnexpectedProposalState.selector,
                proposalId,
                IGovernor.ProposalState.Canceled,
                bytes32(uint256(0x30)) // execute requires Succeeded | Queued
            )
        );
        _executeSetCount(outsider);
        assertEq(target.count(), 0);
    }
}
