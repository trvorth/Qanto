// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Script, console2} from "forge-std/Script.sol";
import {QANTO} from "../contracts/QANTO.sol";
import {QantoTimelock} from "../contracts/QantoTimelock.sol";
import {QantoGovernor} from "../contracts/QantoGovernor.sol";

/**
 * @title DeployGovernance
 * @notice Foundry deployment script materializing
 *         Docs/MAINNET_DEPLOYMENT_RUNBOOK.md §2 (deployment order and
 *         parameters) for the QCP-023 on-chain governance stack.
 *
 *         Order (§2 table):
 *           1. votes-capable `QANTO(admin, initialMinter)` — admin and
 *              initial minter are the deployer; 9 decimals; fresh supply.
 *           2. `QantoTimelock(minDelay, [], [address(0)], deployer)` — the
 *              OZ delay is SECONDS (runbook §2 decision: 172,800 s); the
 *              proposers list is empty because the Governor only exists at
 *              step 3 ([proposer=governor pending]); executors contain
 *              address(0) for §6.3 permissionless execution.
 *           3. `QantoGovernor(token, timelock)` — voting_delay 1,000 blocks,
 *              voting_period 2,000 blocks, proposal_threshold 10,000 QNTO
 *              (10,000 * 10^9 at the 9-decimal base unit) and quorum fraction
 *              10 (10% of supply at snapshot) are pinned by the constructor.
 *           4. Role grants on the Timelock: PROPOSER_ROLE → Governor;
 *              EXECUTOR_ROLE → address(0); CANCELLER_ROLE → every
 *              QANTO_SECURITY_COUNCIL address (skipped with a WARN when the
 *              variable is unset); then DEFAULT_ADMIN_ROLE is handed to the
 *              Timelock itself and the deployer renounces its own admin key
 *              (skipped when QANTO_KEEP_ADMIN=1, staging runs only).
 *           5. Supply handover (§2 step 5) is intentionally out of scope: it
 *              is a separate [DECISION] on minter policy and bridge rewiring.
 *
 *         After broadcasting, the wiring is re-verified on-chain
 *         ({verifyRunbookWiring}) and a machine-readable JSON block with all
 *         deployed addresses and parameters is logged under the
 *         "QANTO_DEPLOYMENT" object key.
 *
 * @dev Run with:
 *            forge script script/DeployGovernance.s.sol -vvv
 *      (add --broadcast/--private-key/--rpc-url for a real deployment).
 *
 *      ENV-VAR CONTRACT:
 *        - QANTO_DEPLOYER              optional; the admin/minter identity.
 *                                      Defaults to the broadcast sender and
 *                                      MUST equal it (the admin renounce is
 *                                      signed by the sender).
 *        - QANTO_TIMELOCK_MINDELAY_SECS
 *                                      optional; timelock minDelay in
 *                                      SECONDS (§6.2 unit divergence). Task
 *                                      contract default: 172_800 (= 2,880
 *                                      blocks ≈ 48 h at 60 s blocks).
 *        - QANTO_SECURITY_COUNCIL      optional; comma-separated addresses
 *                                      receiving CANCELLER_ROLE (§7
 *                                      [DECISION]). Unset → WARN + no
 *                                      canceller grants.
 *        - QANTO_KEEP_ADMIN            optional; "1" (or "true") skips the
 *                                      deployer's DEFAULT_ADMIN_ROLE
 *                                      renounce for staging runs. Default
 *                                      (unset/anything else) = renounce.
 */
contract DeployGovernance is Script {
    // ─── Env-var names (the script's env contract) ────────────────────────────
    string public constant ENV_DEPLOYER = "QANTO_DEPLOYER";
    string public constant ENV_MIN_DELAY = "QANTO_TIMELOCK_MINDELAY_SECS";
    string public constant ENV_SECURITY_COUNCIL = "QANTO_SECURITY_COUNCIL";
    string public constant ENV_KEEP_ADMIN = "QANTO_KEEP_ADMIN";

    // ─── Runbook §2 parameters ────────────────────────────────────────────────
    /// @notice §2 [DECISION] minDelay in SECONDS: 2,880 blocks ≈ 48 h at 60 s.
    uint256 public constant DEFAULT_TIMELOCK_MIN_DELAY = 172_800;
    /// @notice §11 voting_delay: 1,000 blocks (pinned by QantoGovernor).
    uint256 public constant VOTING_DELAY = 1_000;
    /// @notice §11 voting_period: 2,000 blocks (pinned by QantoGovernor).
    uint256 public constant VOTING_PERIOD = 2_000;
    /// @notice §11 proposal_threshold: 10,000 QNTO at 9 decimals.
    uint256 public constant PROPOSAL_THRESHOLD = 10_000 * 10 ** 9;
    /// @notice §5.4 quorum fraction numerator (denominator fixed at 100 = 10%).
    uint256 public constant QUORUM_NUMERATOR = 10;

    struct DeployParams {
        address deployer;
        uint256 minDelay;
        address[] securityCouncil;
        bool keepAdmin;
    }

    struct Deployment {
        QANTO token;
        QantoTimelock timelock;
        QantoGovernor governor;
    }

    /**
     * @notice Deploys the §2 stack and returns the deployed addresses.
     * @dev The deployer (env QANTO_DEPLOYER or the broadcast sender) signs
     *      every step, including the final admin renounce, so it must be the
     *      broadcast sender.
     */
    function run()
        external
        returns (address tokenAddr, address timelockAddr, address governorAddr)
    {
        DeployParams memory params = paramsFromEnv();
        require(
            params.deployer == tx.origin,
            "DeployGovernance: QANTO_DEPLOYER must be the broadcast sender (it signs the admin renounce)"
        );

        vm.startBroadcast();
        Deployment memory deployed = _deployAndWire(params);
        vm.stopBroadcast();

        verifyRunbookWiring(deployed, params);
        string memory json = deploymentReport(deployed, params);
        console2.log("QANTO_DEPLOYMENT %s", json);

        return (address(deployed.token), address(deployed.timelock), address(deployed.governor));
    }

    /**
     * @notice Resolves the env-var contract into {DeployParams}.
     * @dev Public so the deployment smoke test can pin every default.
     */
    function paramsFromEnv() public returns (DeployParams memory params) {
        params.deployer = vm.envOr(ENV_DEPLOYER, tx.origin);
        params.minDelay = vm.envOr(ENV_MIN_DELAY, DEFAULT_TIMELOCK_MIN_DELAY);
        // Explicit string(...) casts: a bare literal would be ambiguous between
        // the string and bytes32 envOr overloads.
        params.securityCouncil = parseSecurityCouncil(vm.envOr(ENV_SECURITY_COUNCIL, string("")));
        params.keepAdmin = _parseKeepAdmin(vm.envOr(ENV_KEEP_ADMIN, string("0")));
    }

    /**
     * @notice External entry running the §2 core sequence WITHOUT broadcast.
     * @dev Used by test/foundry/DeployGovernance.t.sol to drive the exact
     *      production sequence in-process. Every inner call is made by THIS
     *      contract, so the caller must pass `address(this)` as the deployer
     *      (in a real run() the broadcast sender plays that role instead).
     */
    function deployAndWire(DeployParams memory params)
        external
        returns (Deployment memory deployed)
    {
        return _deployAndWire(params);
    }

    /**
     * @notice The §2 steps 1-4 core sequence, in runbook order.
     */
    function _deployAndWire(DeployParams memory params)
        internal
        returns (Deployment memory deployed)
    {
        // Step 1: votes-capable QANTO — fresh supply, admin + PAUSER_ROLE and
        // BRIDGE_ROLE (initial minter) land on the deployer until handover.
        deployed.token = new QANTO(params.deployer, params.deployer);

        // Step 2: Timelock. proposers is EMPTY — [proposer=governor pending]:
        // the Governor only exists at step 3 and receives PROPOSER_ROLE right
        // after. executors = [address(0)] opens execution (§6.3). minDelay is
        // SECONDS, not blocks (§2's §6.2 unit divergence).
        address[] memory proposers = new address[](0);
        address[] memory executors = new address[](1);
        executors[0] = address(0);
        deployed.timelock =
            new QantoTimelock(params.minDelay, proposers, executors, params.deployer);

        // Step 3: Governor — §11 parameters (1,000 / 2,000 blocks, 10,000 QNTO
        // threshold) and the §5.4 quorum fraction (10) live in its constructor.
        deployed.governor = new QantoGovernor(deployed.token, deployed.timelock);

        // Step 4: role grants. The deployer still holds DEFAULT_ADMIN_ROLE
        // here (OZ 5.6 grants the optional admin ONLY that role).
        (bytes32 proposerRole, bytes32 executorRole, bytes32 cancellerRole, bytes32 adminRole) =
            _timelockRoles(deployed.timelock);

        deployed.timelock.grantRole(proposerRole, address(deployed.governor));
        deployed.timelock.grantRole(executorRole, address(0));

        if (params.securityCouncil.length == 0) {
            console2.log(
                "WARN: %s unset - no CANCELLER_ROLE granted; emergency cancel stays unavailable until the timelock grants it via a proposal",
                ENV_SECURITY_COUNCIL
            );
        } else {
            for (uint256 i = 0; i < params.securityCouncil.length; ++i) {
                deployed.timelock.grantRole(cancellerRole, params.securityCouncil[i]);
            }
        }

        // Admin handover: the Timelock already holds DEFAULT_ADMIN_ROLE over
        // itself (OZ 5.6 self-administration); make that explicit, then drop
        // the deployer's key unless this is a staging run.
        deployed.timelock.grantRole(adminRole, address(deployed.timelock));
        if (params.keepAdmin) {
            console2.log(
                "WARN: %s=1 - keeping the deployer's DEFAULT_ADMIN_ROLE (staging only)",
                ENV_KEEP_ADMIN
            );
        } else {
            deployed.timelock.renounceRole(adminRole, params.deployer);
        }
    }

    /**
     * @notice Re-reads the deployed wiring and asserts it matches runbook §2.
     * @dev Called after vm.stopBroadcast() (view calls are not broadcast).
     */
    function verifyRunbookWiring(Deployment memory d, DeployParams memory p) public view {
        require(
            address(d.governor.timelock()) == address(d.timelock),
            "governor not routed to the timelock"
        );
        require(d.governor.votingDelay() == VOTING_DELAY, "voting_delay must be 1,000 blocks (S11)");
        require(
            d.governor.votingPeriod() == VOTING_PERIOD, "voting_period must be 2,000 blocks (S11)"
        );
        require(
            d.governor.proposalThreshold() == PROPOSAL_THRESHOLD,
            "threshold must be 10,000 QNTO (S11)"
        );
        require(
            d.governor.quorumNumerator() == QUORUM_NUMERATOR, "quorum fraction must be 10 (S5.4)"
        );
        require(d.timelock.getMinDelay() == p.minDelay, "timelock minDelay mismatch");
        require(d.token.totalSupply() == 0, "QANTO must deploy with fresh, zero supply");
        require(
            d.token.hasRole(d.token.DEFAULT_ADMIN_ROLE(), p.deployer),
            "token admin must be the deployer"
        );
        require(
            d.token.hasRole(d.token.BRIDGE_ROLE(), p.deployer), "token minter must be the deployer"
        );

        (bytes32 proposerRole, bytes32 executorRole, bytes32 cancellerRole, bytes32 adminRole) =
            _timelockRoles(d.timelock);
        require(
            d.timelock.hasRole(proposerRole, address(d.governor)),
            "governor must hold PROPOSER_ROLE"
        );
        require(
            !d.timelock.hasRole(proposerRole, p.deployer), "deployer must not hold PROPOSER_ROLE"
        );
        require(
            d.timelock.hasRole(executorRole, address(0)), "execution must be permissionless (S6.3)"
        );
        for (uint256 i = 0; i < p.securityCouncil.length; ++i) {
            require(
                d.timelock.hasRole(cancellerRole, p.securityCouncil[i]),
                "council member must hold CANCELLER_ROLE"
            );
        }
        require(
            !d.timelock.hasRole(cancellerRole, address(d.governor)),
            "governor must not hold CANCELLER_ROLE (S7)"
        );
        require(
            d.timelock.hasRole(adminRole, address(d.timelock)),
            "timelock must hold DEFAULT_ADMIN_ROLE over itself"
        );
        if (p.keepAdmin) {
            require(
                d.timelock.hasRole(adminRole, p.deployer),
                "QANTO_KEEP_ADMIN: deployer must keep DEFAULT_ADMIN_ROLE"
            );
        } else {
            require(
                !d.timelock.hasRole(adminRole, p.deployer),
                "deployer must renounce DEFAULT_ADMIN_ROLE"
            );
        }
    }

    /**
     * @notice Machine-readable deployment block (all addresses + parameters).
     * @dev Returns the accumulated "QANTO_DEPLOYMENT" JSON object; run() logs
     *      it after broadcasting, and the smoke test parses it back.
     */
    function deploymentReport(Deployment memory d, DeployParams memory p)
        public
        returns (string memory json)
    {
        string memory obj = "QANTO_DEPLOYMENT";
        vm.serializeAddress(obj, "token", address(d.token));
        vm.serializeAddress(obj, "timelock", address(d.timelock));
        vm.serializeAddress(obj, "governor", address(d.governor));
        vm.serializeUint(obj, "chain_id", block.chainid);
        vm.serializeUint(obj, "timelock_min_delay_secs", p.minDelay);
        vm.serializeUint(obj, "governor_voting_delay_blocks", VOTING_DELAY);
        vm.serializeUint(obj, "governor_voting_period_blocks", VOTING_PERIOD);
        vm.serializeUint(obj, "governor_proposal_threshold", PROPOSAL_THRESHOLD);
        vm.serializeUint(obj, "governor_quorum_fraction_numerator", QUORUM_NUMERATOR);
        vm.serializeAddress(obj, "deployer", p.deployer);
        vm.serializeBool(obj, "deployer_admin_renounced", !p.keepAdmin);
        vm.serializeAddress(obj, "security_council", p.securityCouncil);
        json = vm.serializeString(obj, "source", "Docs/MAINNET_DEPLOYMENT_RUNBOOK.md section 2");
    }

    /**
     * @notice Parses the QANTO_SECURITY_COUNCIL value: comma-separated
     *         addresses, whitespace tolerated, empty entries skipped.
     */
    function parseSecurityCouncil(string memory csv)
        public
        pure
        returns (address[] memory council)
    {
        string[] memory parts = vm.split(csv, ",");
        uint256 count;
        for (uint256 i = 0; i < parts.length; ++i) {
            if (bytes(vm.trim(parts[i])).length != 0) {
                ++count;
            }
        }
        council = new address[](count);
        uint256 j;
        for (uint256 i = 0; i < parts.length; ++i) {
            string memory part = vm.trim(parts[i]);
            if (bytes(part).length != 0) {
                council[j] = vm.parseAddress(part);
                ++j;
            }
        }
    }

    /// @notice "1" or "true" enables the staging keep-admin flag; all else = renounce.
    function _parseKeepAdmin(string memory raw) internal pure returns (bool keepAdmin) {
        return keccak256(bytes(raw)) == keccak256(bytes("1"))
            || keccak256(bytes(raw)) == keccak256(bytes("true"));
    }

    /// @dev Hoisted TimelockController role constants (external constant reads → view).
    function _timelockRoles(QantoTimelock timelock)
        internal
        view
        returns (
            bytes32 proposerRole,
            bytes32 executorRole,
            bytes32 cancellerRole,
            bytes32 adminRole
        )
    {
        proposerRole = timelock.PROPOSER_ROLE();
        executorRole = timelock.EXECUTOR_ROLE();
        cancellerRole = timelock.CANCELLER_ROLE();
        adminRole = timelock.DEFAULT_ADMIN_ROLE();
    }
}
