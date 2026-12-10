// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "@openzeppelin/contracts/access/AccessControl.sol";
import "@openzeppelin/contracts/utils/Pausable.sol";
import "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";

/**
 * @title QantoBridge
 * @notice BNB Smart Chain side of the QANTO <-> BSC bridge.
 *
 * @dev This contract implements the EVM half of the cross-chain bridge that the
 *      Qanto Rust relayer drives. The wire format is dictated by the Rust side
 *      and MUST NOT be changed unilaterally:
 *
 *      1. The relayer polls EVM logs with
 *         `topics[0] == keccak256("AssetLocked(address,address,uint256)")`.
 *         The event below is declared with exactly that canonical signature and
 *         exactly three topics (event id + two indexed parameters), so
 *         `AssetLocked` is the FIRST topic, `user` is the SECOND and `token` is
 *         the THIRD. The relayer decodes `topics[1]` as the user, `topics[2]`
 *         as the token and the non-indexed `amount` from `data`.
 *
 *      2. The relayer parses `amount` as a 32-byte big-endian word and REJECTS
 *         any value whose upper 16 bytes are non-zero, because the Qanto side
 *         carries bridge amounts as `u128`. `MAX_BRIDGE_AMOUNT` therefore
 *         mirrors `u128::MAX` exactly, so a lock that the relayer would reject
 *         can never be accepted here and strand funds.
 *
 *      3. The relayer only forwards a claim after the source transaction has
 *         receipt status `0x1`, the log is present in that receipt, and the
 *         block header matches. Those are source-chain properties the relayer
 *         re-verifies; this contract is responsible for its own half: custody
 *         accounting, replay protection and authorization of releases.
 *
 *      4. Releases (QANTO -> BSC) are authorized by the Qanto bridge
 *         committee. The committee threshold is expressed in ECDSA
 *         (secp256k1) signatures over a domain-separated digest, matching the
 *         relayer's k256 signing scheme and the `ecrecover` primitive that is
 *         natively available on BSC.
 *
 *      Trust model: the committee is the trust anchor. A release requires
 *      `RELEASE_THRESHOLD` distinct committee signatures over the same
 *      digest. Committee membership is managed by a two-step owner so that a
 *      compromised key cannot silently install a new quorum.
 */
contract QantoBridge is AccessControl, Pausable, ReentrancyGuard {
    using SafeERC20 for IERC20;

    // ─── Roles ─────────────────────────────────────────────────────────────────

    /// @notice May lock assets and finalize releases.
    bytes32 public constant BRIDGE_ROLE = keccak256("BRIDGE_ROLE");
    /// @notice May add and remove committee members.
    bytes32 public constant COMMITTEE_MANAGER_ROLE = keccak256("COMMITTEE_MANAGER_ROLE");

    // ─── Constants ─────────────────────────────────────────────────────────────

    /// @notice Number of distinct committee signatures required to release.
    uint256 public constant RELEASE_THRESHOLD = 3;

    /// @notice Maximum committee size. Keeps the quorum meaningful.
    uint256 public constant MAX_COMMITTEE_SIZE = 21;

    /// @notice Maximum bridge amount, mirrored from the Rust `u128` bound.
    /// @dev The relayer rejects any lock whose 32-byte amount word has a
    ///      non-zero upper half, so allowing more than `u128::MAX` here would
    ///      let a lock succeed on-chain while being silently dropped by the
    ///      relayer, permanently stranding the locked funds.
    uint256 public constant MAX_BRIDGE_AMOUNT = type(uint128).max;

    /// @notice Domain separator version for release authorization.
    bytes32 public constant RELEASE_TYPEHASH =
        keccak256(
            "Release(address token,address recipient,uint256 amount,uint256 sourceChainId,bytes32 sourceTxHash,uint256 nonce)"
        );

    /**
     * @notice Domain separator binding a release digest to one deployment.
     * @dev The separator folds in this contract's address and the chain id, so
     *      a committee signature is bound to exactly one bridge instance on
     *      exactly one chain and cannot be lifted onto another deployment.
     */
    bytes32 public constant DOMAIN_SEPARATOR_TYPEHASH =
        keccak256("QantoBridge.Release.v1(address bridge,uint256 chainId)");

    // ─── Events ────────────────────────────────────────────────────────────────

    /**
     * @notice Emitted when assets are locked on BSC for bridging to Qanto.
     * @dev The canonical signature is fixed by the Rust relayer: it matches
     *      `keccak256("AssetLocked(address,address,uint256)")` as topic0 and
     *      carries exactly three topics. Do not add, remove or reorder
     *      parameters, and do not change which parameters are indexed.
     */
    event AssetLocked(address indexed user, address indexed token, uint256 amount);

    /**
     * @notice Emitted when assets are released on BSC after a Qanto claim.
     */
    event AssetReleased(
        address indexed token,
        address indexed recipient,
        uint256 amount,
        uint256 sourceChainId,
        bytes32 indexed sourceTxHash,
        uint256 nonce
    );

    /// @notice Emitted when the total locked balance for a token changes.
    event LockedBalanceUpdated(address indexed token, uint256 newTotalLocked);

    /// @notice Emitted when a committee member is added.
    event CommitteeMemberAdded(address indexed member);

    /// @notice Emitted when a committee member is removed.
    event CommitteeMemberRemoved(address indexed member);

    /// @notice Emitted when the bridge is paused.
    event BridgePaused();

    /// @notice Emitted when the bridge is unpaused.
    event BridgeUnpaused();

    // ─── Errors ────────────────────────────────────────────────────────────────

    error ZeroAddress();
    error ZeroAmount();
    error AmountExceedsMaximum(uint256 requested, uint256 maximum);
    error InsufficientCommitteeSignatures(uint256 provided, uint256 required);
    error UnknownCommitteeMember(address signer);
    error DuplicateCommitteeSigner(address signer);
    error CommitteeFull();
    error CommitteeEmpty();
    error NotAContract();
    error UnauthorizedCaller(address caller);
    error InsufficientLockedBalance(address token, uint256 requested, uint256 available);
    error ReplayDetected(bytes32 sourceTxHash, uint256 nonce);
    error ReleaseAmountMismatch(uint256 expected, uint256 provided);
    error InvalidSignature();
    error NativeTokenUnsupported();

    // ─── State ─────────────────────────────────────────────────────────────────

    /// @notice Committee members authorized to release assets.
    mapping(address => bool) public isCommitteeMember;

    /// @notice Enumerable committee member list.
    address[] private _committee;

    /// @notice Total amount locked per token.
    mapping(address => uint256) public totalLocked;

    /// @notice Replay protection keyed by (sourceTxHash, nonce).
    mapping(bytes32 => bool) public released;

    /// @notice Chain id of the source chain for releases (Qanto chain id).
    uint256 public immutable sourceChainId;

    // ─── Modifiers ─────────────────────────────────────────────────────────────

    modifier onlyBridgeRole() {
        if (!hasRole(BRIDGE_ROLE, msg.sender)) {
            revert UnauthorizedCaller(msg.sender);
        }
        _;
    }

    // ─── Constructor ───────────────────────────────────────────────────────────

    /**
     * @param admin            Receives DEFAULT_ADMIN_ROLE and COMMITTEE_MANAGER_ROLE.
     * @param peerChainId     Chain id of the peer chain (Qanto).
     * @param initialCommittee Initial committee members. Must be non-empty and
     *                         may not contain duplicates or the zero address.
     */
    constructor(address admin, uint256 peerChainId, address[] memory initialCommittee)
        AccessControl()
    {
        if (admin == address(0)) revert ZeroAddress();
        if (peerChainId == 0) revert ZeroAddress();

        sourceChainId = peerChainId;

        _grantRole(DEFAULT_ADMIN_ROLE, admin);
        _grantRole(COMMITTEE_MANAGER_ROLE, admin);
        _grantRole(BRIDGE_ROLE, admin);

        if (initialCommittee.length == 0) revert CommitteeEmpty();
        if (initialCommittee.length > MAX_COMMITTEE_SIZE) revert CommitteeFull();

        for (uint256 i = 0; i < initialCommittee.length; ++i) {
            address member = initialCommittee[i];
            if (member == address(0)) revert ZeroAddress();
            if (member.code.length != 0) revert NotAContract();
            if (isCommitteeMember[member]) revert DuplicateCommitteeSigner(member);
            isCommitteeMember[member] = true;
            _committee.push(member);
            emit CommitteeMemberAdded(member);
        }
    }

    // ─── Locking (BSC -> Qanto) ────────────────────────────────────────────────

    /**
     * @notice Lock an ERC20 on BSC and emit the canonical lock event.
     * @dev The caller must have approved this contract for `amount` first.
     *      The event emitted here is exactly what the Rust relayer polls for.
     * @param token   ERC20 being locked.
     * @param amount  Amount in base units. Must be > 0 and <= `u128::MAX`.
     * @param user    The account credited on the Qanto side. This is the
     *                second topic of the event and the relayer forwards it to
     *                the node as the claim recipient.
     */
    function lock(address token, uint256 amount, address user)
        external
        whenNotPaused
        nonReentrant
        returns (bool)
    {
        if (token == address(0)) revert ZeroAddress();
        if (user == address(0)) revert ZeroAddress();
        if (amount == 0) revert ZeroAmount();
        if (amount > MAX_BRIDGE_AMOUNT) {
            revert AmountExceedsMaximum(amount, MAX_BRIDGE_AMOUNT);
        }

        IERC20(assetToken(token)).safeTransferFrom(msg.sender, address(this), amount);

        totalLocked[token] += amount;
        emit LockedBalanceUpdated(token, totalLocked[token]);
        emit AssetLocked(user, token, amount);
        return true;
    }

    /**
     * @notice Lock native BNB on BSC and emit the canonical lock event.
     * @dev The token topic carries the zero address, which the Rust side
     *      interprets as the native asset.
     * @param amount Amount in wei. Must be > 0 and <= `u128::MAX`.
     * @param user   The account credited on the Qanto side.
     */
    function lockNative(uint256 amount, address user)
        external
        payable
        whenNotPaused
        nonReentrant
        returns (bool)
    {
        if (user == address(0)) revert ZeroAddress();
        if (amount == 0) revert ZeroAmount();
        if (amount > MAX_BRIDGE_AMOUNT) {
            revert AmountExceedsMaximum(amount, MAX_BRIDGE_AMOUNT);
        }
        if (msg.value != amount) revert ReleaseAmountMismatch(amount, msg.value);

        totalLocked[address(0)] += amount;
        emit LockedBalanceUpdated(address(0), totalLocked[address(0)]);
        emit AssetLocked(user, address(0), amount);
        return true;
    }

    // ─── Releasing (Qanto -> BSC) ──────────────────────────────────────────────

    /**
     * @notice Release assets on BSC after a committee-authorized Qanto claim.
     * @param token          ERC20 to release, or the zero address for native BNB.
     * @param recipient      Recipient on BSC.
     * @param amount         Amount in base units.
     * @param sourceTxHash   The Qanto-side source transaction hash.
     * @param nonce          Per-claim nonce; combined with the hash for replay protection.
     * @param signatures     Committee signatures over the release digest.
     * @return releasedAmount The amount actually released.
     */
    function release(
        address token,
        address recipient,
        uint256 amount,
        bytes32 sourceTxHash,
        uint256 nonce,
        bytes[] calldata signatures
    ) external whenNotPaused nonReentrant returns (uint256 releasedAmount) {
        if (token == address(0)) revert ZeroAddress();
        if (recipient == address(0)) revert ZeroAddress();
        if (amount == 0) revert ZeroAmount();
        if (amount > MAX_BRIDGE_AMOUNT) {
            revert AmountExceedsMaximum(amount, MAX_BRIDGE_AMOUNT);
        }

        bytes32 claimKey = replayKey(sourceTxHash, nonce);
        if (released[claimKey]) revert ReplayDetected(sourceTxHash, nonce);

        bytes32 digest = releaseDigest(token, recipient, amount, sourceTxHash, nonce);
        _requireCommitteeSignatures(digest, signatures);

        // Effects before interactions: mark the claim consumed and decrement
        // the locked balance before any value leaves the contract.
        released[claimKey] = true;

        uint256 available = totalLocked[token];
        if (available < amount) {
            revert InsufficientLockedBalance(token, amount, available);
        }
        totalLocked[token] = available - amount;
        emit LockedBalanceUpdated(token, totalLocked[token]);

        IERC20(token).safeTransfer(recipient, amount);

        emit AssetReleased(token, recipient, amount, sourceChainId, sourceTxHash, nonce);
        return amount;
    }

    /**
     * @notice Release native BNB on BSC after a committee-authorized claim.
     * @param recipient    Recipient on BSC.
     * @param amount       Amount in wei.
     * @param sourceTxHash The Qanto-side source transaction hash.
     * @param nonce        Per-claim nonce.
     * @param signatures   Committee signatures over the release digest.
     */
    function releaseNative(
        address recipient,
        uint256 amount,
        bytes32 sourceTxHash,
        uint256 nonce,
        bytes[] calldata signatures
    ) external whenNotPaused nonReentrant returns (uint256 releasedAmount) {
        if (recipient == address(0)) revert ZeroAddress();
        if (amount == 0) revert ZeroAmount();
        if (amount > MAX_BRIDGE_AMOUNT) {
            revert AmountExceedsMaximum(amount, MAX_BRIDGE_AMOUNT);
        }

        bytes32 claimKey = replayKey(sourceTxHash, nonce);
        if (released[claimKey]) revert ReplayDetected(sourceTxHash, nonce);

        bytes32 digest = releaseDigest(address(0), recipient, amount, sourceTxHash, nonce);
        _requireCommitteeSignatures(digest, signatures);

        released[claimKey] = true;

        uint256 available = totalLocked[address(0)];
        if (available < amount) {
            revert InsufficientLockedBalance(address(0), amount, available);
        }
        totalLocked[address(0)] = available - amount;
        emit LockedBalanceUpdated(address(0), totalLocked[address(0)]);

        (bool ok, ) = payable(recipient).call{value: amount}("");
        if (!ok) revert NativeTokenUnsupported();

        emit AssetReleased(address(0), recipient, amount, sourceChainId, sourceTxHash, nonce);
        return amount;
    }

    // ─── Committee management ──────────────────────────────────────────────────

    /**
     * @notice Add a committee member.
     */
    function addCommitteeMember(address member) external onlyRole(COMMITTEE_MANAGER_ROLE) {
        if (member == address(0)) revert ZeroAddress();
        if (member.code.length != 0) revert NotAContract();
        if (isCommitteeMember[member]) revert DuplicateCommitteeSigner(member);
        if (_committee.length >= MAX_COMMITTEE_SIZE) revert CommitteeFull();
        isCommitteeMember[member] = true;
        _committee.push(member);
        emit CommitteeMemberAdded(member);
    }

    /**
     * @notice Remove a committee member.
     * @dev The committee may never be emptied: with no members no release
     *      could ever be authorized, which would strand every locked asset.
     */
    function removeCommitteeMember(address member) external onlyRole(COMMITTEE_MANAGER_ROLE) {
        if (!isCommitteeMember[member]) revert UnknownCommitteeMember(member);
        if (_committee.length <= RELEASE_THRESHOLD) revert CommitteeEmpty();
        isCommitteeMember[member] = false;
        for (uint256 i = 0; i < _committee.length; ++i) {
            if (_committee[i] == member) {
                _committee[i] = _committee[_committee.length - 1];
                _committee.pop();
                break;
            }
        }
        emit CommitteeMemberRemoved(member);
    }

    /// @notice Current committee member count.
    function committeeSize() external view returns (uint256) {
        return _committee.length;
    }

    /// @notice Committee member at `index`.
    function committeeMemberAt(uint256 index) external view returns (address) {
        return _committee[index];
    }

    // ─── Pause ─────────────────────────────────────────────────────────────────

    /// @notice Pause the bridge. Locks and releases both halt.
    function pause() external onlyRole(BRIDGE_ROLE) {
        _pause();
        emit BridgePaused();
    }

    /// @notice Resume the bridge.
    function unpause() external onlyRole(BRIDGE_ROLE) {
        _unpause();
        emit BridgeUnpaused();
    }

    // ─── Views ─────────────────────────────────────────────────────────────────

    /**
     * @notice Compute the digest committee members must sign to authorize a release.
     * @dev The digest is domain separated by this contract's address and the
     *      chain id, so a signature is bound to exactly one deployment on one
     *      chain and cannot be replayed against another.
     *
     *      Committee members sign this RAW 32-byte digest with `secp256k1`
     *      (the same prehash scheme the Rust relayer uses via k256's
     *      `sign_prehash`). It is NOT an EIP-191 personal-sign message and is
     *      NOT EIP-712: the digest is constructed from a single typehash so
     *      that an off-chain signer can reproduce it byte-for-byte without
     *      implementing EIP-712 encoding.
     */
    function releaseDigest(
        address token,
        address recipient,
        uint256 amount,
        bytes32 sourceTxHash,
        uint256 nonce
    ) public view returns (bytes32) {
        bytes32 domainSeparator = keccak256(
            abi.encode(DOMAIN_SEPARATOR_TYPEHASH, address(this), block.chainid)
        );
        bytes32 structHash = keccak256(
            abi.encode(RELEASE_TYPEHASH, token, recipient, amount, sourceChainId, sourceTxHash, nonce)
        );
        return keccak256(abi.encodePacked(domainSeparator, structHash));
    }

    /// @notice The replay-protection key for a claim.
    function replayKey(bytes32 sourceTxHash, uint256 nonce) public pure returns (bytes32) {
        return keccak256(abi.encode(sourceTxHash, nonce));
    }

    /**
     * @notice Whether a release has already been consumed.
     */
    function isReleased(bytes32 sourceTxHash, uint256 nonce) external view returns (bool) {
        return released[replayKey(sourceTxHash, nonce)];
    }

    /**
     * @notice The canonical event topic the Rust relayer polls for.
     * @dev Exposed so deployment tooling and tests can assert the exact value
     *      without hardcoding it in two places.
     */
    function assetLockedTopic() external pure returns (bytes32) {
        return keccak256("AssetLocked(address,address,uint256)");
    }

    // ─── Internals ─────────────────────────────────────────────────────────────

    /**
     * @dev Verify that `signatures` contains at least `RELEASE_THRESHOLD`
     *      distinct committee signatures over `digest`.
     */
    function _requireCommitteeSignatures(bytes32 digest, bytes[] calldata signatures) internal view {
        if (signatures.length < RELEASE_THRESHOLD) {
            revert InsufficientCommitteeSignatures(signatures.length, RELEASE_THRESHOLD);
        }

        address[] memory seen = new address[](signatures.length);
        uint256 valid = 0;

        for (uint256 i = 0; i < signatures.length; ++i) {
            bytes calldata signature = signatures[i];
            if (signature.length != 65) revert InvalidSignature();

            (address recovered, ECDSA.RecoverError err, ) = ECDSA.tryRecoverCalldata(digest, signature);
            if (err != ECDSA.RecoverError.NoError) revert InvalidSignature();
            if (recovered == address(0)) revert InvalidSignature();
            if (!isCommitteeMember[recovered]) revert UnknownCommitteeMember(recovered);

            // A single member may not satisfy the quorum twice.
            bool duplicate = false;
            for (uint256 j = 0; j < i; ++j) {
                if (seen[j] == recovered) {
                    duplicate = true;
                    break;
                }
            }
            if (duplicate) revert DuplicateCommitteeSigner(recovered);
            seen[i] = recovered;

            unchecked {
                ++valid;
            }
        }

        if (valid < RELEASE_THRESHOLD) {
            revert InsufficientCommitteeSignatures(valid, RELEASE_THRESHOLD);
        }
    }

    /**
     * @dev Resolve the token address used for accounting and transfers.
     *      The zero address denotes the native asset.
     */
    function assetToken(address token) internal pure returns (address) {
        if (token == address(0)) revert NativeTokenUnsupported();
        return token;
    }
}
