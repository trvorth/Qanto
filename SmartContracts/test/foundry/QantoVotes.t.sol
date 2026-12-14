// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test} from "forge-std/Test.sol";
import {IGovernor} from "@openzeppelin/contracts/governance/IGovernor.sol";
import {TimelockController} from "@openzeppelin/contracts/governance/TimelockController.sol";
import {IAccessControl} from "@openzeppelin/contracts/access/IAccessControl.sol";
import {Pausable} from "@openzeppelin/contracts/utils/Pausable.sol";
import {QANTO} from "../../contracts/QANTO.sol";
import {QantoGovernor} from "../../contracts/QantoGovernor.sol";
import {QantoTimelock} from "../../contracts/QantoTimelock.sol";
import {GovernanceTargetMock} from "./mocks/GovernanceTargetMock.sol";

/**
 * @notice Foundry tests for the voting-power integration of the REAL QNTO
 *         token (QCP-023 §0.5 activation blocker closure).
 *
 * @dev QANTO now extends OpenZeppelin ERC20Votes (balance checkpoints +
 *      delegation), so the deployed QantoGovernor - which requires IVotes -
 *      can be constructed against the real token instead of a stand-in
 *      (MockVotesToken). QCP-023 §4: voting power = balance at the snapshot
 *      block + delegated power, no decay; §4.3: 9 decimals everywhere.
 *
 *      Coverage map for this file:
 *        (a) mint via the test minter path, self-delegate, getVotes == balance
 *        (b) transfers move votes (once the recipient self-delegates)
 *        (c) bridge-role mint/burnFromBridge adjust a delegated holder's votes
 *        (d) an undelegated balance carries ZERO votes (delegation is opt-in)
 *        (e) delegate-by-sig: NOT required for this milestone - no test
 *            (EIP712 is still initialized in the constructor because OZ 5.6's
 *            `Votes` leaves its (name, version) constructor unresolved)
 *        (f) pastVotesLookup: checkpoints let getVotes read earlier blocks
 *        (g) the FULL stack integration: the REAL QANTO wired into
 *            QantoGovernor proposes and votes (bottom of this file)
 *
 *      Unit conventions, both coming from the repo itself:
 *        - 9 decimals (QANTO.decimals(), foundry.toml): QNTO = 1e9.
 *        - `mintTestnet` is the DEFAULT_ADMIN_ROLE issuance path and reverts
 *          off BSC testnet chain id 97, so tests wrap it in vm.chainId(97).
 *        - The bridge `mint` path is vm.prank'd from the constructor-granted
 *          BRIDGE_ROLE holder, exactly as QANTOToken.t.sol does.
 */
contract QantoVotesTest is Test {
    QANTO internal token;

    address internal admin = makeAddr("qanto-admin");
    address internal bridgeSigner = makeAddr("qanto-bridge");
    address internal holder = makeAddr("holder");
    address internal recipient = makeAddr("recipient");
    address internal outsider = makeAddr("outsider");

    // QNTO uses 9 decimals everywhere (QANTO.sol, foundry.toml).
    uint256 internal constant QNTO = 1e9;

    function setUp() public {
        token = new QANTO(admin, bridgeSigner);
    }

    // ─── (a) mint via the test minter path + self-delegation ─────────────────

    function test_SelfDelegatedBalanceEqualsVotes() public {
        // The admin test-minter path is chain-id gated (NotTestnet elsewhere).
        vm.chainId(97);
        vm.prank(admin);
        token.mintTestnet(holder, 1_000 * QNTO);

        vm.prank(holder);
        token.delegate(holder);

        assertEq(token.decimals(), 9, "votes integration must keep the 9-decimal base unit");
        assertEq(token.delegates(holder), holder, "self-delegation must be recorded");
        assertEq(token.balanceOf(holder), 1_000 * QNTO);
        assertEq(token.getVotes(holder), 1_000 * QNTO, "self-delegated balance must equal votes");
        // ERC6372 lookups must target a SETTLED timepoint (strictly < clock()).
        // vm.getBlockNumber() instead of raw block.number: under via_ir the
        // compiler caches plain environment reads across vm.roll mutations
        // (forge lint: environment-read-across-mutation).
        uint256 settledAt = vm.getBlockNumber();
        vm.roll(settledAt + 1);
        assertEq(token.getPastTotalSupply(settledAt), 1_000 * QNTO, "total supply checkpoint must track supply");
    }

    function test_TestnetMintOutsideChain97RevertsExact() public {
        // forge's default chain id (31337) is not 97: the guard must hold even
        // with votes in the inheritance chain.
        vm.expectRevert(QANTO.NotTestnet.selector);
        vm.prank(admin);
        token.mintTestnet(holder, 1 * QNTO);
    }

    // ─── (b) transfers move votes ─────────────────────────────────────────────

    function test_TransferMovesVotesWithBalances() public {
        vm.prank(bridgeSigner);
        token.mint(holder, 100 * QNTO);
        vm.prank(holder);
        token.delegate(holder);
        assertEq(token.getVotes(holder), 100 * QNTO, "precondition: delegated");

        // To an UNDELEGATED recipient: the sender loses the power, the
        // recipient gains none (it has no delegatee yet).
        vm.prank(holder);
        token.transfer(recipient, 40 * QNTO);
        assertEq(token.getVotes(holder), 60 * QNTO, "votes must leave with the balance");
        assertEq(token.getVotes(recipient), 0, "an undelegated recipient holds no votes");

        // The recipient self-delegates: its balance becomes voting power.
        vm.prank(recipient);
        token.delegate(recipient);
        assertEq(token.getVotes(recipient), 40 * QNTO, "votes must follow the balance after delegation");

        // Transfers between two delegated holders move power on both sides.
        vm.prank(recipient);
        token.transfer(holder, 10 * QNTO);
        assertEq(token.getVotes(holder), 70 * QNTO);
        assertEq(token.getVotes(recipient), 30 * QNTO);
    }

    // ─── (c) bridge mint / burnFromBridge adjust delegated votes ──────────────

    function test_BridgeMintAndBurnAdjustDelegatedVotes() public {
        vm.prank(bridgeSigner);
        token.mint(holder, 50 * QNTO);
        vm.prank(holder);
        token.delegate(holder);
        assertEq(token.getVotes(holder), 50 * QNTO);

        // A bridge mint to an already-delegated holder must credit votes.
        vm.prank(bridgeSigner);
        token.mint(holder, 25 * QNTO);
        assertEq(token.balanceOf(holder), 75 * QNTO);
        assertEq(token.getVotes(holder), 75 * QNTO, "bridge mint must increase delegated votes");

        // A bridge burn must debit the same checkpoints (QANTO -> Qanto chain).
        vm.prank(bridgeSigner);
        token.burnFromBridge(holder, 30 * QNTO);
        assertEq(token.balanceOf(holder), 45 * QNTO);
        assertEq(token.getVotes(holder), 45 * QNTO, "bridge burn must decrease delegated votes");
    }

    // ─── (d) undelegated balances carry ZERO votes ────────────────────────────

    function test_UndelegatedBalanceCarriesZeroVotes() public {
        vm.prank(bridgeSigner);
        token.mint(holder, 100 * QNTO);

        assertEq(token.balanceOf(holder), 100 * QNTO, "the balance exists");
        assertEq(token.delegates(holder), address(0), "no delegatee recorded");
        assertEq(token.getVotes(holder), 0, "delegation is required for voting power");

        // Even the past lookup sees zero power: only delegation writes
        // per-account checkpoints. ERC6372 lookups must target a SETTLED
        // timepoint (strictly < clock()). vm.getBlockNumber() instead of raw
        // block.number: plain environment reads get cached across vm.roll
        // mutations under via_ir (forge lint: environment-read-across-mutation).
        uint256 settledAt = vm.getBlockNumber();
        vm.roll(settledAt + 1);
        assertEq(token.getPastVotes(holder, settledAt), 0);
    }

    // ─── (f) checkpoint history (pastVotesLookup) ─────────────────────────────

    function test_PastVotesLookupReflectsEarlierBalance() public {
        vm.roll(10);
        vm.prank(bridgeSigner);
        token.mint(holder, 100 * QNTO);
        vm.prank(holder);
        token.delegate(holder); // checkpoint: 100 QNTO @ block 10

        vm.roll(20);
        vm.prank(bridgeSigner);
        token.mint(holder, 150 * QNTO); // checkpoint: 250 QNTO @ block 20

        vm.roll(30);
        vm.prank(holder);
        token.transfer(recipient, 100 * QNTO); // checkpoint: 150 QNTO @ block 30

        // Settle block 30 so its checkpoints become ERC6372-lookup-able.
        vm.roll(31);

        // Live power reflects the latest state; lookups at earlier blocks must
        // replay the exact historical balances (§4: snapshot semantics).
        assertEq(token.getVotes(holder), 150 * QNTO);
        assertEq(token.getPastVotes(holder, 10), 100 * QNTO, "checkpoint at block 10");
        assertEq(token.getPastVotes(holder, 20), 250 * QNTO, "checkpoint at block 20");
        assertEq(token.getPastVotes(holder, 30), 150 * QNTO, "checkpoint at block 30");
        assertEq(token.getPastVotes(recipient, 30), 0, "recipient is still undelegated");
        assertEq(token.getPastTotalSupply(10), 100 * QNTO, "total checkpoint at block 10");
        assertEq(token.getPastTotalSupply(20), 250 * QNTO, "total checkpoint at block 20");
        assertEq(token.getPastTotalSupply(30), 250 * QNTO, "burns/mints, not transfers, move total supply");
    }

    // ─── supply-cap and pause behavior must survive the votes inheritance ─────

    function test_SupplyCapStillEnforcedThroughVotesChain() public {
        // Hoisted before vm.prank: getters after a prank would consume it.
        uint256 cap = token.MAX_SUPPLY();
        uint256 headroom = 1 * QNTO;
        vm.prank(bridgeSigner);
        token.mint(holder, cap - headroom);
        assertEq(token.totalSupply(), cap - headroom);

        vm.expectRevert(abi.encodeWithSelector(QANTO.SupplyCapExceeded.selector, 2 * QNTO, headroom));
        vm.prank(bridgeSigner);
        token.mint(holder, 2 * QNTO);
        assertEq(token.totalSupply(), cap - headroom, "the cap must still bind");
    }

    function test_PauseStillBlocksBridgeMintThroughVotesChain() public {
        bytes32 pauserRole = token.PAUSER_ROLE();
        vm.prank(admin);
        token.pause();

        vm.expectRevert(Pausable.EnforcedPause.selector);
        vm.prank(bridgeSigner);
        token.mint(holder, 1 * QNTO);

        vm.prank(admin);
        token.unpause();
        assertTrue(token.hasRole(pauserRole, admin), "sanity: role wiring unchanged");
        vm.prank(bridgeSigner);
        token.mint(holder, 1 * QNTO);
        assertEq(token.getVotes(holder), 0, "undelegated: mint after unpause carries no votes");
    }

    function test_MintByNonBridgeStillRevertsExactRole() public {
        bytes32 bridgeRole = token.BRIDGE_ROLE();
        vm.expectRevert(
            abi.encodeWithSelector(IAccessControl.AccessControlUnauthorizedAccount.selector, outsider, bridgeRole)
        );
        vm.prank(outsider);
        token.mint(holder, 1 * QNTO);
    }
}

/**
 * @notice (g) End-to-end wiring: the REAL QNTO into QantoGovernor.
 *
 * @dev QCP-023 §0.5 recorded that QantoGovernor could not be activated
 *      against QANTO because the token lacked IVotes. QANTO now extends
 *      ERC20Votes, so the exact production construction
 *      `new QantoGovernor(realQanto, timelock)` must compile, deploy, and
 *      accept a threshold proposal from a self-delegated whale.
 */
contract QantoGovernorRealTokenIntegrationTest is Test {
    QANTO internal token;
    QantoGovernor internal governor;
    QantoTimelock internal timelock;
    GovernanceTargetMock internal target;

    address internal admin = makeAddr("qanto-admin");
    address internal bridgeSigner = makeAddr("qanto-bridge");
    address internal whale = makeAddr("whale");
    address internal smallWhale = makeAddr("small-whale");

    // QNTO uses 9 decimals everywhere (QANTO.sol, foundry.toml).
    uint256 internal constant QNTO = 1e9;

    // QCP-023 §11: proposal threshold = 10,000 QNTO at the 9-decimal unit.
    uint256 internal constant PROPOSAL_THRESHOLD = 10_000 * QNTO;
    uint256 internal constant VOTING_DELAY = 1_000;
    uint256 internal constant VOTING_PERIOD = 2_000;

    // §6.2 production delay is 2,880 blocks; OZ's timelock is timestamp based,
    // so tests use a short delay (mirrors QantoGovernor.t.sol).
    uint256 internal constant TIMELOCK_DELAY = 60;

    function setUp() public {
        token = new QANTO(admin, bridgeSigner);
        target = new GovernanceTargetMock();

        // The whale funds its proposal power via the production bridge path.
        vm.prank(bridgeSigner);
        token.mint(whale, PROPOSAL_THRESHOLD);
        // Just below the threshold for the exact-revert assertion.
        vm.prank(bridgeSigner);
        token.mint(smallWhale, PROPOSAL_THRESHOLD - 1);

        vm.prank(whale);
        token.delegate(whale);
        vm.prank(smallWhale);
        token.delegate(smallWhale);

        // §3.1/§6.1: the governor is the ONLY timelock proposer/executor.
        address[] memory noProposers = new address[](0);
        address[] memory noExecutors = new address[](0);
        timelock = new QantoTimelock(TIMELOCK_DELAY, noProposers, noExecutors, address(this));
        governor = new QantoGovernor(token, timelock);
        timelock.grantRole(timelock.PROPOSER_ROLE(), address(governor));
        timelock.grantRole(timelock.EXECUTOR_ROLE(), address(governor));
        timelock.grantRole(timelock.CANCELLER_ROLE(), address(governor));
    }

    function test_RealQantoWiresIntoGovernorAndProposes() public {
        // The production wiring target: the REAL QANTO satisfies IVotes.
        assertEq(address(governor.token()), address(token), "governor must be bound to the REAL QNTO");

        address[] memory targets = new address[](1);
        targets[0] = address(target);
        uint256[] memory values = new uint256[](1);
        values[0] = 0;
        bytes[] memory calldatas = new bytes[](1);
        calldatas[0] = abi.encodeCall(GovernanceTargetMock.setCount, (42));
        string memory description = "QCP-023 s0.5: first proposal on the real QNTO";

        // OZ checks the proposer's power at clock()-1, so settle one block
        // after the delegation before proposing (mirrors QantoGovernor.t.sol).
        // vm.getBlockNumber() instead of raw block.number: plain environment
        // reads get cached across vm.roll mutations under via_ir.
        uint256 settledAt = vm.getBlockNumber();
        vm.roll(settledAt + 1);
        vm.prank(whale);
        uint256 proposalId = governor.propose(targets, values, calldatas, description);

        assertTrue(proposalId != 0, "the REAL QNTO must let a self-delegated whale propose");
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Pending));
        assertEq(governor.proposalSnapshot(proposalId), settledAt + 1 + VOTING_DELAY, "S11: 1000-block delay");

        // The real token's checkpoints feed the vote weight (IVotes reads).
        vm.roll(governor.proposalSnapshot(proposalId) + 1);
        vm.prank(whale);
        uint256 weight = governor.castVote(proposalId, 1); // 1 = VoteType.For
        assertEq(weight, PROPOSAL_THRESHOLD, "vote weight must come from the REAL QNTO balance");
        (, uint256 forVotes,) = governor.proposalVotes(proposalId);
        assertEq(forVotes, PROPOSAL_THRESHOLD);

        // Quorum is 1/10 of the snapshot supply (§5.4): 10,000 of 10,000
        // exceeds the 1,000 QNTO quorum, so the proposal must succeed.
        vm.roll(governor.proposalDeadline(proposalId) + 1);
        assertEq(uint8(governor.state(proposalId)), uint8(IGovernor.ProposalState.Succeeded));
    }

    function test_RealQantoProposeBelowThresholdRevertsExact() public {
        address[] memory targets = new address[](1);
        targets[0] = address(target);
        uint256[] memory values = new uint256[](1);
        values[0] = 0;
        bytes[] memory calldatas = new bytes[](1);
        calldatas[0] = abi.encodeCall(GovernanceTargetMock.setCount, (42));
        string memory description = "below the S11 threshold on the real QNTO";

        // vm.getBlockNumber() instead of raw block.number: plain environment
        // reads get cached across vm.roll mutations under via_ir.
        vm.roll(vm.getBlockNumber() + 1);
        vm.prank(smallWhale);
        vm.expectRevert(
            abi.encodeWithSelector(
                IGovernor.GovernorInsufficientProposerVotes.selector,
                smallWhale,
                PROPOSAL_THRESHOLD - 1,
                PROPOSAL_THRESHOLD
            )
        );
        governor.propose(targets, values, calldatas, description);
    }
}
