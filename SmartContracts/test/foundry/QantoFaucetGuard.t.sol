// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {Test, Vm} from "forge-std/Test.sol";
import {QantoFaucet} from "../../contracts/QantoFaucet.sol";

/**
 * @notice Foundry tests for the Qanto faucet's production-network guard.
 *
 * @dev The faucet mints a 10,000,000 eQNTO supply. It is a TESTNET-ONLY
 *      primitive and must refuse to exist on any production chain.
 *
 *      BSC mainnet (56) was previously MISSING from the contract's own guard,
 *      which meant a 10,000,000 eQNTO faucet could have been deployed on BNB
 *      Smart Chain mainnet. The deployment script refused to deploy it there,
 *      but the contract's guard is the authoritative boundary and must be
 *      correct on its own. These tests pin the complete list.
 */
contract QantoFaucetGuardTest is Test {
    /// @notice Chain id of the production networks the faucet must refuse.
    function _productionChainIds() internal pure returns (uint256[] memory ids) {
        ids = new uint256[](3);
        ids[0] = 1; // Ethereum Mainnet
        ids[1] = 56; // BNB Smart Chain Mainnet
        ids[2] = 137; // Polygon Mainnet
    }

    function test_FaucetIsRefusedOnEveryProductionChain() public {
        uint256[] memory ids = _productionChainIds();
        for (uint256 i = 0; i < ids.length; ++i) {
            vm.chainId(ids[i]);
            vm.expectRevert(
                abi.encodeWithSelector(QantoFaucet.ProductionNetworkForbidden.selector, ids[i])
            );
            new QantoFaucet();
        }
    }

    function test_FaucetIsAllowedOnBscTestnet() public {
        vm.chainId(97);
        QantoFaucet faucet = new QantoFaucet();
        assertTrue(address(faucet) != address(0));
    }

    function test_FaucetIsAllowedOnQantoTestnet() public {
        vm.chainId(1234);
        QantoFaucet faucet = new QantoFaucet();
        assertTrue(address(faucet) != address(0));
    }

    function test_FaucetIsAllowedOnAnvilLocalChain() public {
        vm.chainId(31337);
        QantoFaucet faucet = new QantoFaucet();
        assertTrue(address(faucet) != address(0));
    }
}
