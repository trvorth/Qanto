// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {ERC20Permit} from "@openzeppelin/contracts/token/ERC20/extensions/ERC20Permit.sol";
import {ERC20Votes} from "@openzeppelin/contracts/token/ERC20/extensions/ERC20Votes.sol";
import {Nonces} from "@openzeppelin/contracts/utils/Nonces.sol";

/**
 * @notice Minimal IVotes token for the QantoGovernor foundry tests.
 *
 * @dev The production wiring requires the voting token to implement IVotes
 *      (ERC20Votes: balance checkpoints + delegation). QANTO.sol deliberately
 *      ships as a plain ERC20, so until a votes-capable token (or wrapper) is
 *      deployed, this mock stands in for the token side of the Governor. It
 *      mirrors the QNTO 9-decimal base unit (see QANTO.sol / foundry.toml).
 */
contract MockVotesToken is ERC20, ERC20Permit, ERC20Votes {
    constructor() ERC20("Mock QNTO", "mQNTO") ERC20Permit("Mock QNTO") {}

    function decimals() public pure override returns (uint8) {
        return 9;
    }

    function mint(address to, uint256 amount) external {
        _mint(to, amount);
    }

    function _update(address from, address to, uint256 value) internal override(ERC20, ERC20Votes) {
        super._update(from, to, value);
    }

    function nonces(address owner) public view override(ERC20Permit, Nonces) returns (uint256) {
        return super.nonces(owner);
    }
}
