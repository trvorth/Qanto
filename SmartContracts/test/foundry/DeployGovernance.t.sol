// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test, Vm} from "forge-std/Test.sol";
import {IGovernor} from "@openzeppelin/contracts/governance/IGovernor.sol";
import {TimelockController} from "@openzeppelin/contracts/governance/TimelockController.sol";
import {DeployGovernance} from "../../script/DeployGovernance.s.sol";
import {QANTO} from "../../contracts/QANTO.sol";
import {QantoTimelock} from "../../contracts/QantoTimelock.sol";
import {QantoGovernor} from "../../contracts/QantoGovernor.sol";
import {GovernanceTargetMock} from "./mocks/GovernanceTargetMock.sol";

/**
 * @notice Deployment smoke test for script/DeployGovernance.s.sol, which
 *         materializes Docs/MAINNET_DEPLOYMENT_RUNBOOK.md §2.
 *
 * @dev The suite drives the script's REAL core sequence ({setUpState} calls
 *      the script's deployAndWire + verifyRunbookWiring) and then asserts the
 *      §2 wiring, plus one full governance cycle against the DEPLOYED trio —
 *      proving the script's parameter wiring, not just that it compiles.
 *
 *      Identity note: deployAndWire is the script's non-broadcast entry. In a
 *      real run() the broadcast sender performs every role grant and the final
 *      admin renounce; in-process, the script CONTRACT plays that sender role,
 *      so the tests pass address(script) as the deployer (QANTO admin/minter,
 *      timelock admin, renounce account). The keep-admin branch and the
 *      council-grant branch are both exercised.
 */
contract DeployGovernanceSmokeTest is Test {
    DeployGovernance internal script;
    GovernanceTargetMock internal target;

    address internal whale = makeAddr("whale");
    address internal belowThreshold = makeAddr("belowThreshold");
    address internal outsider = makeAddr("outsider");
    address internal council1 = makeAddr("council1");
    address internal council2 = makeAddr("council2");

    // QNTO uses 9 decimals everywhere (QANTO.sol, foundry.toml).
    uint256 internal constant QNTO = 1e9;

    // Runbook §2 / QCP-023 §11 deployment parameters.
    uint256 internal constant MIN_DELAY = 172_800;
    uint256 internal constant VOTING_DELAY = 1_000;
    uint256 internal constant VOTING_PERIOD = 2_000;
    uint256 internal constant PROPOSAL_THRESHOLD = 10_000 * QNTO;
    uint256 internal constant QUORUM_NUMERATOR = 10;

    struct Wired {
        QANTO token;
        QantoTimelock timelock;
        QantoGovernor governor;
        DeployGovernance.DeployParams params;
    }

    function setUp() public {
        script = new DeployGovernance();
        target = new GovernanceTargetMock();
    }

    // ─── Core-sequence driver (the script's own code, not a re-implementation) ─

    /// @notice Runs the script's §2 steps 1-4 core sequence + its own wiring
    ///         verification, exactly as run() does between the broadcast pair.
    function setUpState(uint256 minDelay, address[] memory council, bool keepAdmin)
        internal
        returns (Wired memory w)
    {
        w.params = DeployGovernance.DeployParams({
            deployer: address(script),
            minDelay: minDelay,
            securityCouncil: council,
            keepAdmin: keepAdmin
        });
        DeployGovernance.Deployment memory d = script.deployAndWire(w.params);
        script.verifyRunbookWiring(d, w.params);
        w.token = d.token;
        w.timelock = d.timelock;
        w.governor = d.governor;
    }

    // ─── §2 steps 1-4: default wiring (renounce path, no council) ─────────────

    function test_DeploysTrioWithRunbookRolesAndAdminHandover() public {
        Wired memory w = setUpState(MIN_DELAY, new address[](0), false);

        // All three deployed (code exists, not just non-zero addresses).
        assertTrue(address(w.token).code.length > 0, "QANTO must be deployed");
        assertTrue(address(w.timelock).code.length > 0, "QantoTimelock must be deployed");
        assertTrue(address(w.governor).code.length > 0, "QantoGovernor must be deployed");

        // Step 1: votes-capable QANTO, 9 decimals, fresh supply, deployer roles.
        assertEq(w.token.decimals(), 9, "QANTO must keep the 9-decimal base unit");
        assertEq(w.token.totalSupply(), 0, "the votes deployment starts with fresh, zero supply");
        assertTrue(
            w.token.hasRole(w.token.DEFAULT_ADMIN_ROLE(), address(script)), "token admin = deployer"
        );
        assertTrue(
            w.token.hasRole(w.token.BRIDGE_ROLE(), address(script)), "initial minter = deployer"
        );

        // Step 2: delay is the runbook's 172,800 SECONDS (not blocks).
        assertEq(
            w.timelock.getMinDelay(), MIN_DELAY, "minDelay must be 172,800 seconds (S2 decision)"
        );

        // Step 4 roles: PROPOSER = governor, exactly.
        assertTrue(
            w.timelock.hasRole(w.timelock.PROPOSER_ROLE(), address(w.governor)),
            "PROPOSER = governor"
        );
        assertFalse(
            w.timelock.hasRole(w.timelock.PROPOSER_ROLE(), address(script)),
            "deployer is not a proposer"
        );
        assertFalse(
            w.timelock.hasRole(w.timelock.PROPOSER_ROLE(), address(0)), "proposing is not open"
        );

        // Step 4 roles: EXECUTOR contains address(0) (§6.3 permissionless).
        assertTrue(
            w.timelock.hasRole(w.timelock.EXECUTOR_ROLE(), address(0)),
            "execution must be open (S6.3)"
        );

        // Step 4 roles: CANCELLER empty (council unset) and nowhere else.
        assertFalse(w.timelock.hasRole(w.timelock.CANCELLER_ROLE(), address(script)));
        assertFalse(w.timelock.hasRole(w.timelock.CANCELLER_ROLE(), address(w.governor)));
        assertFalse(w.timelock.hasRole(w.timelock.CANCELLER_ROLE(), outsider));

        // Step 4 admin handover: ownership = the timelock itself, deployer gone.
        assertTrue(
            w.timelock.hasRole(w.timelock.DEFAULT_ADMIN_ROLE(), address(w.timelock)),
            "timelock administers itself"
        );
        assertFalse(
            w.timelock.hasRole(w.timelock.DEFAULT_ADMIN_ROLE(), address(script)),
            "deployer must have renounced DEFAULT_ADMIN_ROLE"
        );
        assertFalse(
            w.timelock.hasRole(w.timelock.DEFAULT_ADMIN_ROLE(), address(w.governor)),
            "the governor must not be the timelock admin"
        );

        // Step 3: §11 parameters pinned by the deployed governor itself.
        assertEq(w.governor.votingDelay(), VOTING_DELAY, "voting_delay must be 1,000 blocks (S11)");
        assertEq(
            w.governor.votingPeriod(), VOTING_PERIOD, "voting_period must be 2,000 blocks (S11)"
        );
        assertEq(
            w.governor.proposalThreshold(),
            PROPOSAL_THRESHOLD,
            "threshold must be 10,000 QNTO (S11)"
        );
        assertEq(
            w.governor.quorumNumerator(), QUORUM_NUMERATOR, "quorum fraction must be 10 (S5.4)"
        );
        assertEq(w.governor.quorumDenominator(), 100, "quorum denominator is OZ-fixed at 100");
        assertEq(
            address(w.governor.timelock()),
            address(w.timelock),
            "governor must route to the timelock"
        );
        assertEq(w.governor.name(), "Qanto DAO");
        assertEq(w.governor.CLOCK_MODE(), "mode=blocknumber&from=default", "S11 units are blocks");
    }

    function test_KeepAdminFlagSkipsRenounce() public {
        Wired memory w = setUpState(MIN_DELAY, new address[](0), true);

        // QANTO_KEEP_ADMIN=1 (staging): the deployer KEEPS DEFAULT_ADMIN_ROLE,
        // while the timelock still holds it over itself.
        assertTrue(
            w.timelock.hasRole(w.timelock.DEFAULT_ADMIN_ROLE(), address(script)),
            "staging run must keep the deployer's admin key"
        );
        assertTrue(w.timelock.hasRole(w.timelock.DEFAULT_ADMIN_ROLE(), address(w.timelock)));
    }

    function test_SecurityCouncilReceivesCancellerRole() public {
        address[] memory council = new address[](2);
        council[0] = council1;
        council[1] = council2;

        Wired memory w = setUpState(MIN_DELAY, council, false);

        assertTrue(
            w.timelock.hasRole(w.timelock.CANCELLER_ROLE(), council1),
            "council member 1 = canceller"
        );
        assertTrue(
            w.timelock.hasRole(w.timelock.CANCELLER_ROLE(), council2),
            "council member 2 = canceller"
        );
        // The §7 emergency path is council-only; nobody else got the role.
        assertFalse(w.timelock.hasRole(w.timelock.CANCELLER_ROLE(), address(w.governor)));
        assertFalse(w.timelock.hasRole(w.timelock.CANCELLER_ROLE(), address(script)));
        // The renounce still happened around the council grants.
        assertFalse(w.timelock.hasRole(w.timelock.DEFAULT_ADMIN_ROLE(), address(script)));
    }

    // ─── Env-var contract ─────────────────────────────────────────────────────

    /// @dev Both env phases live in ONE test: tests run in parallel threads
    ///      sharing the process environment, so setEnv from two tests would race.
    function test_ParamsFromEnvReadsTheEnvContract() public {
        // Phase 1: explicitly set values are parsed.
        address envDeployer = makeAddr("envDeployer");
        vm.setEnv("QANTO_DEPLOYER", vm.toString(envDeployer));
        vm.setEnv("QANTO_TIMELOCK_MINDELAY_SECS", "3600");
        vm.setEnv(
            "QANTO_SECURITY_COUNCIL",
            string.concat(vm.toString(council1), " , ", vm.toString(council2))
        );
        vm.setEnv("QANTO_KEEP_ADMIN", "1");

        DeployGovernance.DeployParams memory params = script.paramsFromEnv();

        assertEq(params.deployer, envDeployer, "QANTO_DEPLOYER must be read");
        assertEq(
            params.minDelay, 3600, "QANTO_TIMELOCK_MINDELAY_SECS must override the 172,800 default"
        );
        assertEq(params.securityCouncil.length, 2, "both council addresses must parse");
        assertEq(params.securityCouncil[0], council1);
        assertEq(params.securityCouncil[1], council2);
        assertTrue(params.keepAdmin, "QANTO_KEEP_ADMIN=1 must keep the admin key");

        // Phase 2: neutral values reproduce the production defaults.
        vm.setEnv("QANTO_TIMELOCK_MINDELAY_SECS", "172800");
        vm.setEnv("QANTO_SECURITY_COUNCIL", "");
        vm.setEnv("QANTO_KEEP_ADMIN", "0");

        params = script.paramsFromEnv();

        assertEq(params.minDelay, 172_800, "default minDelay is the S2 decision value");
        assertEq(params.securityCouncil.length, 0, "empty council value = no cancellers");
        assertFalse(params.keepAdmin, "default is to renounce");
    }

    function test_ParseSecurityCouncilToleratesWhitespaceAndEmptyEntries() public view {
        address[] memory empty = script.parseSecurityCouncil("");
        assertEq(empty.length, 0);

        address[] memory pair = script.parseSecurityCouncil(
            string.concat(" ", vm.toString(council1), " , ", vm.toString(council2), ",,")
        );
        assertEq(pair.length, 2, "whitespace and empty entries must be tolerated");
        assertEq(pair[0], council1);
        assertEq(pair[1], council2);

        address[] memory single = script.parseSecurityCouncil(vm.toString(council1));
        assertEq(single.length, 1);
        assertEq(single[0], council1);
    }

    function test_ParseSecurityCouncilRevertsOnMalformedAddress() public {
        vm.expectRevert();
        script.parseSecurityCouncil("0xdeadbeef");
    }

    // ─── Machine-readable deployment report ───────────────────────────────────

    function test_DeploymentReportIsMachineReadableJson() public {
        address[] memory council = new address[](1);
        council[0] = council1;
        Wired memory w = setUpState(MIN_DELAY, council, false);

        string memory json = script.deploymentReport(_deployment(w), w.params);

        assertEq(
            vm.parseJsonAddress(json, ".token"),
            address(w.token),
            "report must carry the token address"
        );
        assertEq(
            vm.parseJsonAddress(json, ".timelock"),
            address(w.timelock),
            "report must carry the timelock address"
        );
        assertEq(
            vm.parseJsonAddress(json, ".governor"),
            address(w.governor),
            "report must carry the governor address"
        );
        assertEq(vm.parseJsonUint(json, ".timelock_min_delay_secs"), MIN_DELAY);
        assertEq(vm.parseJsonUint(json, ".governor_voting_delay_blocks"), VOTING_DELAY);
        assertEq(vm.parseJsonUint(json, ".governor_voting_period_blocks"), VOTING_PERIOD);
        assertEq(vm.parseJsonUint(json, ".governor_proposal_threshold"), PROPOSAL_THRESHOLD);
        assertEq(vm.parseJsonUint(json, ".governor_quorum_fraction_numerator"), QUORUM_NUMERATOR);
        assertEq(vm.parseJsonAddress(json, ".deployer"), address(script));
        assertTrue(vm.parseJsonBool(json, ".deployer_admin_renounced"));
        address[] memory parsedCouncil = vm.parseJsonAddressArray(json, ".security_council");
        assertEq(parsedCouncil.length, 1);
        assertEq(parsedCouncil[0], council1);
    }

    // ─── §2 step 6: end-to-end governance cycle against the DEPLOYED trio ─────

    function test_EndToEndGovernanceCycleAgainstDeployedTrio() public {
        Wired memory w = setUpState(MIN_DELAY, new address[](0), false);

        // A threshold-exact whale: 10,000 QNTO — the §11 proposal threshold.
        // It is also the ONLY holder, so quorum = 10% of supply = 1,000 QNTO.
        vm.prank(address(script)); // the script's deployer holds BRIDGE_ROLE
        w.token.mint(whale, PROPOSAL_THRESHOLD);
        // vm.getBlockNumber() (not block.number): reads across vm.roll in the
        // same frame are exactly the unsafe pattern forge's lint warns about.
        vm.roll(vm.getBlockNumber() + 1);
        vm.prank(whale);
        w.token.delegate(whale);

        // Propose a timelock-routed call from the 10,000e9 whale (power is
        // checked at clock() - 1, so settle one block after delegating).
        address[] memory targets = new address[](1);
        targets[0] = address(target);
        uint256[] memory values = new uint256[](1);
        values[0] = 0;
        bytes[] memory calldatas = new bytes[](1);
        calldatas[0] = abi.encodeCall(GovernanceTargetMock.setCount, (42));
        string memory description = "Qanto deployment smoke: set target count to 42";

        vm.roll(vm.getBlockNumber() + 1);
        uint256 proposeBlock = vm.getBlockNumber();
        vm.prank(whale);
        uint256 proposalId = w.governor.propose(targets, values, calldatas, description);
        assertEq(
            w.governor.proposalSnapshot(proposalId),
            proposeBlock + VOTING_DELAY,
            "1,000-block delay"
        );

        vm.roll(w.governor.proposalSnapshot(proposalId) + 1);
        vm.prank(whale);
        assertEq(
            w.governor.castVote(proposalId, 1), PROPOSAL_THRESHOLD, "whale votes its full power"
        );
        assertEq(
            w.governor.quorum(w.governor.proposalSnapshot(proposalId)),
            PROPOSAL_THRESHOLD / 10,
            "quorum is 10% of the supply at snapshot"
        );

        vm.roll(w.governor.proposalDeadline(proposalId) + 1);
        assertEq(uint8(w.governor.state(proposalId)), uint8(IGovernor.ProposalState.Succeeded));

        // Queue: the governor is the sole PROPOSER (§6.1); anyone may trigger.
        vm.recordLogs();
        vm.prank(outsider);
        w.governor.queue(targets, values, calldatas, keccak256(bytes(description)));
        bytes32 operationId = _scheduledOperationId();
        assertTrue(operationId != bytes32(0), "queue must emit CallScheduled");
        uint256 queueTime = vm.getBlockTimestamp();
        assertEq(w.governor.proposalEta(proposalId), queueTime + MIN_DELAY, "eta = now + 172,800 s");
        assertTrue(w.timelock.isOperationPending(operationId));

        // Warp past the §2 minDelay, then ANYONE executes (§6.3).
        vm.warp(queueTime + MIN_DELAY);
        vm.prank(outsider);
        w.governor.execute(targets, values, calldatas, keccak256(bytes(description)));

        // The routed call really executed through the timelock.
        assertEq(target.count(), 42, "the proposal must have executed");
        assertEq(
            target.lastCaller(), address(w.timelock), "execution must flow through the timelock"
        );
        assertEq(uint8(w.governor.state(proposalId)), uint8(IGovernor.ProposalState.Executed));
        assertTrue(w.timelock.isOperationDone(operationId), "the timelock operation must be done");
    }

    function test_BelowThresholdHolderCannotProposeOnTheDeployedTrio() public {
        Wired memory w = setUpState(MIN_DELAY, new address[](0), false);

        vm.prank(address(script));
        w.token.mint(belowThreshold, PROPOSAL_THRESHOLD - 1);
        vm.roll(vm.getBlockNumber() + 1);
        vm.prank(belowThreshold);
        w.token.delegate(belowThreshold);
        vm.roll(vm.getBlockNumber() + 1);

        address[] memory targets = new address[](1);
        targets[0] = address(target);
        uint256[] memory values = new uint256[](1);
        bytes[] memory calldatas = new bytes[](1);
        vm.expectRevert(
            abi.encodeWithSelector(
                IGovernor.GovernorInsufficientProposerVotes.selector,
                belowThreshold,
                PROPOSAL_THRESHOLD - 1,
                PROPOSAL_THRESHOLD
            )
        );
        vm.prank(belowThreshold);
        w.governor.propose(targets, values, calldatas, "under the 10,000 QNTO threshold");
    }

    // ─── Helpers ──────────────────────────────────────────────────────────────

    function _deployment(Wired memory w)
        internal
        pure
        returns (DeployGovernance.Deployment memory d)
    {
        d.token = w.token;
        d.timelock = w.timelock;
        d.governor = w.governor;
    }

    /// @dev First TimelockController.CallScheduled topic in the recorded logs.
    function _scheduledOperationId() internal returns (bytes32 operationId) {
        Vm.Log[] memory logs = vm.getRecordedLogs();
        for (uint256 i = 0; i < logs.length; ++i) {
            if (logs[i].topics[0] == TimelockController.CallScheduled.selector) {
                operationId = logs[i].topics[1];
                break;
            }
        }
    }
}
