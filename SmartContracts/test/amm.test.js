import { expect } from "chai";
import { network } from "hardhat";

const { ethers, networkHelpers } = await network.create();
const { time } = networkHelpers;

// ─── Test tokens ─────────────────────────────────────────────────────────────

const TestToken = {
  type: "contract",
  name: "TestToken",
  sources: {
    "contracts/TestToken.sol": {
      content: `
        // SPDX-License-Identifier: MIT
        pragma solidity ^0.8.24;

        import "@openzeppelin/contracts/token/ERC20/ERC20.sol";

        contract TestToken is ERC20 {
            uint8 private immutable _decimals;

            constructor(string memory name_, string memory symbol_, uint8 decimals_) ERC20(name_, symbol_) {
                _decimals = decimals_;
            }

            function decimals() public view override returns (uint8) {
                return _decimals;
            }

            function mint(address to, uint256 amount) external {
                _mint(to, amount);
            }
        }
      `,
    },
  },
};

// A fee-on-transfer token used to exercise the supporting swap path.
const FeeToken = {
  type: "contract",
  name: "FeeToken",
  sources: {
    "contracts/FeeToken.sol": {
      content: `
        // SPDX-License-Identifier: MIT
        pragma solidity ^0.8.24;

        import "@openzeppelin/contracts/token/ERC20/ERC20.sol";

        contract FeeToken is ERC20 {
            uint8 private immutable _decimals;
            uint256 public feeBps = 100; // 1%

            constructor(string memory name_, string memory symbol_, uint8 decimals_) ERC20(name_, symbol_) {
                _decimals = decimals_;
            }

            function decimals() public view override returns (uint8) {
                return _decimals;
            }

            function mint(address to, uint256 amount) external {
                _mint(to, amount);
            }

            function _update(address from, address to, uint256 value) internal override {
                if (from != address(0) && to != address(0) && value > 0) {
                    uint256 fee = (value * feeBps) / 10000;
                    super._update(from, address(0xFEE), fee);
                    super._update(from, to, value - fee);
                } else {
                    super._update(from, to, value);
                }
            }
        }
      `,
    },
  },
};

// ─── Helpers ─────────────────────────────────────────────────────────────────

/// Integer square root (Babylonian), matching the on-chain implementation.
function isqrt(value) {
  if (value < 2n) return value;
  let z = value;
  let x = value / 2n + 1n;
  while (x < z) {
    z = x;
    x = (value / x + x) / 2n;
  }
  return z;
}

const A0 = ethers.parseUnits("1000", 18);
const B0 = ethers.parseUnits("2000", 18);
const ZERO = ethers.parseUnits("0", 18);

async function deployFixture() {
  const [owner, alice, bob] = await ethers.getSigners();

  const TestTokenFactory = await ethers.getContractFactory("TestToken");
  const tokenA = await TestTokenFactory.deploy("Token A", "TKA", 18);
  await tokenA.waitForDeployment();
  const tokenB = await TestTokenFactory.deploy("Token B", "TKB", 18);
  await tokenB.waitForDeployment();

  const Factory = await ethers.getContractFactory("QantoSwapFactory");
  const factory = await Factory.deploy(owner.address);
  await factory.waitForDeployment();

  const Router = await ethers.getContractFactory("QantoSwapRouter");
  const router = await Router.deploy(await factory.getAddress(), await tokenA.getAddress());
  await router.waitForDeployment();

  const pairTx = await factory.createPair(await tokenA.getAddress(), await tokenB.getAddress());
  await pairTx.wait(1);
  const pairAddress = await factory.getPair(await tokenA.getAddress(), await tokenB.getAddress());

  const Pair = await ethers.getContractFactory("QantoSwapPair");
  const pair = await Pair.attach(pairAddress);

  await tokenA.mint(alice.address, A0 * 100n);
  await tokenB.mint(alice.address, B0 * 100n);
  await tokenA.mint(bob.address, A0 * 100n);
  await tokenB.mint(bob.address, B0 * 100n);

  // Approve the router (never the pools) for the maximum amount, matching how
  // the dapp approves the router before a swap.
  const MAX = ethers.MaxUint256;
  await tokenA.connect(alice).approve(await router.getAddress(), MAX);
  await tokenB.connect(alice).approve(await router.getAddress(), MAX);
  await tokenA.connect(bob).approve(await router.getAddress(), MAX);
  await tokenB.connect(bob).approve(await router.getAddress(), MAX);

  return { owner, alice, bob, tokenA, tokenB, factory, router, pair, pairAddress };
}

describe("QantoSwapFactory", function () {
  it("deploys with the fee setter as owner", async function () {
    const { factory, owner } = await networkHelpers.loadFixture(deployFixture);
    expect(await factory.feeToSetter()).to.equal(owner.address);
  });

  it("creates a pair and indexes it both ways", async function () {
    const { factory, tokenA, tokenB, pairAddress } =
      await networkHelpers.loadFixture(deployFixture);

    expect(pairAddress).to.not.equal(ethers.ZeroAddress);
    expect(await factory.getPair(await tokenA.getAddress(), await tokenB.getAddress())).to.equal(
      pairAddress,
    );
    expect(await factory.getPair(await tokenB.getAddress(), await tokenA.getAddress())).to.equal(
      pairAddress,
    );
    expect(await factory.allPairsLength()).to.equal(1n);
  });

  it("refuses to create a duplicate pair", async function () {
    const { factory, tokenA, tokenB } = await networkHelpers.loadFixture(deployFixture);
    await expect(
      factory.createPair(await tokenA.getAddress(), await tokenB.getAddress()),
    ).to.be.revertedWithCustomError(factory, "PairAlreadyExists");
  });

  it("refuses identical tokens", async function () {
    const { factory, tokenA } = await networkHelpers.loadFixture(deployFixture);
    await expect(
      factory.createPair(await tokenA.getAddress(), await tokenA.getAddress()),
    ).to.be.revertedWithCustomError(factory, "IdenticalAddresses");
  });

  it("exposes the pair init code hash for deterministic address computation", async function () {
    const { factory } = await networkHelpers.loadFixture(deployFixture);
    const hash = await factory.pairInitCodeHash();
    expect(hash).to.not.equal(ethers.ZeroHash);
  });
});

describe("QantoSwapPair", function () {
  it("mints LP tokens on the first deposit", async function () {
    const { alice, tokenA, tokenB, router, pair } =
      await networkHelpers.loadFixture(deployFixture);


    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        A0,
        B0,
        0,
        0,
        alice.address,
        deadline,
      );

    const reserves = await pair.getReserves();
    expect(reserves[0]).to.equal(A0);
    expect(reserves[1]).to.equal(B0);
    expect(await pair.totalSupply()).to.be.greaterThan(0n);
  });

  it("locks MINIMUM_LIQUIDITY at the zero address forever", async function () {
    const { alice, tokenA, tokenB, router, pair } =
      await networkHelpers.loadFixture(deployFixture);


    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        A0,
        B0,
        0,
        0,
        alice.address,
        deadline,
      );

    // The first 1000 LP units are permanently locked. This is what makes the
    // first-depositor share inflation attack unprofitable.
    expect(await pair.balanceOf(ethers.ZeroAddress)).to.equal(1000n);
  });

  it("refuses to swap when the constant product invariant would break", async function () {
    const { alice, tokenA, tokenB, router, pair } =
      await networkHelpers.loadFixture(deployFixture);

    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        A0,
        B0,
        0,
        0,
        alice.address,
        deadline,
      );

    // Ask for far more than the pool can pay while sending nothing in.
    await expect(
      pair.swap(0, B0 * 2n, alice.address, "0x"),
    ).to.be.revertedWithCustomError(pair, "InsufficientLiquidity");
  });

  it("rejects a swap with callback data (flash swaps unsupported)", async function () {
    const { alice, tokenA, tokenB, router, pair } =
      await networkHelpers.loadFixture(deployFixture);

    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        A0,
        B0,
        0,
        0,
        alice.address,
        deadline,
      );

    await expect(
      pair.swap(0, 1n, alice.address, "0x1234"),
    ).to.be.revertedWithCustomError(pair, "FlashSwapNotSupported");
  });
});

describe("QantoSwapRouter", function () {
  it("quotes an output amount that reflects the 0.30% fee", async function () {
    const { router } = await networkHelpers.loadFixture(deployFixture);

    const amountIn = ethers.parseUnits("100", 18);
    const reserveIn = ethers.parseUnits("1000", 18);
    const reserveOut = ethers.parseUnits("2000", 18);

    const amountOut = await router.getAmountOut(amountIn, reserveIn, reserveOut);

    // 100 * 997 * 2000 / (1000 * 1000 + 100 * 997)
    const expected = (amountIn * 997n * reserveOut) / (reserveIn * 1000n + amountIn * 997n);
    expect(amountOut).to.equal(expected);
    // A naive no-fee quote would be 200; the fee makes it strictly smaller.
    expect(amountOut).to.be.lessThan((amountIn * reserveOut) / reserveIn);
  });

  it("adds liquidity and mints LP tokens proportional to the deposit", async function () {
    const { alice, tokenA, tokenB, router, pair } =
      await networkHelpers.loadFixture(deployFixture);

    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);

    await router
      .connect(alice)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        A0,
        B0,
        0,
        0,
        alice.address,
        deadline,
      );

    const lpBalance = await pair.balanceOf(alice.address);
    expect(lpBalance).to.be.greaterThan(0n);
    // Exact integer square root of (A0 * B0), minus the locked minimum.
    const expected = isqrt(A0 * B0) - 1000n;
    expect(lpBalance).to.equal(expected);
  });

  it("ENFORCES the minimum amount on addLiquidity", async function () {
    const { alice, tokenA, tokenB, router } = await networkHelpers.loadFixture(deployFixture);

    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);

    // The caller demands MORE token B than it is willing to deposit, so the
    // request must be rejected rather than silently under-filled.
    await expect(
      router
        .connect(alice)
        .addLiquidity(
          await tokenA.getAddress(),
          await tokenB.getAddress(),
          A0,
          B0,
          0,
          B0 * 2n,
          alice.address,
          deadline,
        ),
    ).to.be.revertedWithCustomError(router, "InsufficientAmount");
  });

  it("ENFORCES the deadline on addLiquidity", async function () {
    const { alice, tokenA, tokenB, router } = await networkHelpers.loadFixture(deployFixture);


    const deadline = BigInt(Math.floor(Date.now() / 1000) - 3600);
    await expect(
      router
        .connect(alice)
        .addLiquidity(
          await tokenA.getAddress(),
          await tokenB.getAddress(),
          A0,
          B0,
          0,
          0,
          alice.address,
          deadline,
        ),
    ).to.be.revertedWithCustomError(router, "DeadlineExpired");
  });

  it("swaps tokens and returns the expected output", async function () {
    const { alice, tokenA, tokenB, router, pair } =
      await networkHelpers.loadFixture(deployFixture);

    let deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        A0,
        B0,
        0,
        0,
        alice.address,
        deadline,
      );

    const amountIn = ethers.parseUnits("100", 18);
    const before = await tokenB.balanceOf(alice.address);

    deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .swapExactTokensForTokens(
        amountIn,
        0,
        [await tokenA.getAddress(), await tokenB.getAddress()],
        alice.address,
        deadline,
      );

    const after = await tokenB.balanceOf(alice.address);
    expect(after - before).to.be.greaterThan(0n);

    // The pool must have received the input token and paid out the output
    // token. Asserting on balances avoids depending on the pair's internal
    // token ordering.
    expect(await tokenA.balanceOf(await pair.getAddress())).to.equal(A0 + amountIn);
    expect(await tokenB.balanceOf(await pair.getAddress())).to.be.lessThan(B0);
  });

  it("ENFORCES amountOutMin on a swap (slippage protection)", async function () {
    const { alice, tokenA, tokenB, router } = await networkHelpers.loadFixture(deployFixture);

    let deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        A0,
        B0,
        0,
        0,
        alice.address,
        deadline,
      );

    const amountIn = ethers.parseUnits("100", 18);
    // Ask for far more output than the pool can possibly deliver.
    await expect(
      router
        .connect(alice)
        .swapExactTokensForTokens(
          amountIn,
          B0,
          [await tokenA.getAddress(), await tokenB.getAddress()],
          alice.address,
          deadline,
        ),
    ).to.be.revertedWithCustomError(router, "InsufficientOutputAmount");
  });

  it("ENFORCES the deadline on a swap", async function () {
    const { alice, tokenA, tokenB, router } = await networkHelpers.loadFixture(deployFixture);

    let deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        A0,
        B0,
        0,
        0,
        alice.address,
        deadline,
      );

    const expired = BigInt(Math.floor(Date.now() / 1000) - 1);
    await expect(
      router
        .connect(alice)
        .swapExactTokensForTokens(
          ethers.parseUnits("100", 18),
          0,
          [await tokenA.getAddress(), await tokenB.getAddress()],
          alice.address,
          expired,
        ),
    ).to.be.revertedWithCustomError(router, "DeadlineExpired");
  });

  it("preserves the constant product invariant across a swap", async function () {
    const { alice, tokenA, tokenB, router, pair } =
      await networkHelpers.loadFixture(deployFixture);

    let deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        A0,
        B0,
        0,
        0,
        alice.address,
        deadline,
      );

    const before = await pair.getReserves();
    const kBefore = before[0] * before[1];

    deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .swapExactTokensForTokens(
        ethers.parseUnits("100", 18),
        0,
        [await tokenA.getAddress(), await tokenB.getAddress()],
        alice.address,
        deadline,
      );

    const after = await pair.getReserves();
    const kAfter = after[0] * after[1];
    // The invariant may only grow (fees accrue to the pool), never shrink.
    expect(kAfter).to.be.greaterThanOrEqual(kBefore);
  });

  it("removes liquidity and returns the proportional reserves", async function () {
    const { alice, tokenA, tokenB, router, pair } =
      await networkHelpers.loadFixture(deployFixture);

    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        A0,
        B0,
        0,
        0,
        alice.address,
        deadline,
      );

    const lpBalance = await pair.balanceOf(alice.address);
    const tokenABefore = await tokenA.balanceOf(alice.address);

    // The LP token must be approved to the router before it can be redeemed.
    await pair.connect(alice).approve(await router.getAddress(), lpBalance);

    await router
      .connect(alice)
      .removeLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        lpBalance,
        0,
        0,
        alice.address,
        deadline,
      );

    const tokenAAfter = await tokenA.balanceOf(alice.address);
    expect(tokenAAfter - tokenABefore).to.be.greaterThan(0n);
    expect(await pair.balanceOf(alice.address)).to.equal(0n);
  });

  it("reverts a swap through a path with no pair", async function () {
    const { alice, tokenA, router } = await networkHelpers.loadFixture(deployFixture);

    // A token that was never paired with anything.
    const TestTokenFactory = await ethers.getContractFactory("TestToken");
    const lonely = await TestTokenFactory.deploy("Lonely", "LON", 18);
    await lonely.waitForDeployment();

    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await expect(
      router
        .connect(alice)
        .swapExactTokensForTokens(
          ethers.parseUnits("1", 18),
          0,
          [await tokenA.getAddress(), await lonely.getAddress()],
          alice.address,
          deadline,
        ),
    ).to.be.revertedWithCustomError(router, "NoPairFound");
  });

  it("rejects a path shorter than two tokens", async function () {
    const { alice, tokenA, router } = await networkHelpers.loadFixture(deployFixture);

    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await expect(
      router
        .connect(alice)
        .swapExactTokensForTokens(
          ethers.parseUnits("1", 18),
          0,
          [await tokenA.getAddress()],
          alice.address,
          deadline,
        ),
    ).to.be.revertedWithCustomError(router, "InvalidPath");
  });

  it("rejects a zero recipient", async function () {
    const { alice, tokenA, tokenB, router } = await networkHelpers.loadFixture(deployFixture);

    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await expect(
      router
        .connect(alice)
        .swapExactTokensForTokens(
          ethers.parseUnits("1", 18),
          0,
          [await tokenA.getAddress(), await tokenB.getAddress()],
          ethers.ZeroAddress,
          deadline,
        ),
    ).to.be.revertedWithCustomError(router, "InvalidRecipient");
  });

  it("quotes a multi-hop path", async function () {
    const { alice, tokenA, tokenB, router } = await networkHelpers.loadFixture(deployFixture);

    // Create a second pair with a third token.
    const TestTokenFactory = await ethers.getContractFactory("TestToken");
    const tokenC = await TestTokenFactory.deploy("Token C", "TKC", 18);
    await tokenC.waitForDeployment();

    const factoryAddress = await router.factory();
    const Factory = await ethers.getContractFactory("QantoSwapFactory");
    const factory = await Factory.attach(factoryAddress);

    await (await factory.createPair(await tokenA.getAddress(), await tokenC.getAddress())).wait(1);
    await (await factory.createPair(await tokenC.getAddress(), await tokenB.getAddress())).wait(1);

    // Seed the second pool.
    await tokenC.mint(alice.address, A0 * 10n);
    await tokenB.mint(alice.address, A0 * 10n);
    await tokenC.connect(alice).approve(await router.getAddress(), ethers.MaxUint256);

    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);
    await router
      .connect(alice)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenC.getAddress(),
        A0,
        A0,
        0,
        0,
        alice.address,
        deadline,
      );
    await router
      .connect(alice)
      .addLiquidity(
        await tokenC.getAddress(),
        await tokenB.getAddress(),
        A0,
        A0,
        0,
        0,
        alice.address,
        deadline,
      );

    const amounts = await router.getAmountsOut(ethers.parseUnits("10", 18), [
      await tokenA.getAddress(),
      await tokenC.getAddress(),
      await tokenB.getAddress(),
    ]);
    expect(amounts.length).to.equal(3);
    expect(amounts[2]).to.be.greaterThan(0n);
  });

  it("does not let the first depositor capture a later depositor's funds", async function () {
    const { owner, alice, bob, tokenA, tokenB, router, pair } =
      await networkHelpers.loadFixture(deployFixture);

    const deadline = BigInt(Math.floor(Date.now() / 1000) + 3600);

    // The attacker makes a tiny first deposit.
    const small = ethers.parseUnits("100", 18);
    await tokenA.mint(owner.address, small * 2n);
    await tokenB.mint(owner.address, small * 2n);
    await tokenA.connect(owner).approve(await router.getAddress(), ethers.MaxUint256);
    await tokenB.connect(owner).approve(await router.getAddress(), ethers.MaxUint256);
    await router
      .connect(owner)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        small,
        small,
        0,
        0,
        owner.address,
        deadline,
      );

    // The attacker then donates a large amount of token A directly to the
    // pool, which inflates the token A per LP token ratio.
    const donation = ethers.parseUnits("50000", 18);
    await tokenA.mint(owner.address, donation);
    await tokenA.connect(owner).transfer(await pair.getAddress(), donation);

    // A victim deposits at the inflated ratio.
    const deposit = ethers.parseUnits("100", 18);
    await tokenA.connect(bob).approve(await router.getAddress(), ethers.MaxUint256);
    await tokenB.connect(bob).approve(await router.getAddress(), ethers.MaxUint256);
    await router
      .connect(bob)
      .addLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        deposit,
        deposit,
        0,
        0,
        bob.address,
        deadline,
      );

    // The victim redeems immediately. Because MINIMUM_LIQUIDITY is locked at
    // the zero address, the victim's share of the pool is strictly less than
    // the donation-inflated balance would suggest: the attacker cannot walk
    // away with the victim's deposit.
    // The victim redeems immediately.
    const bobLp = await pair.balanceOf(bob.address);
    await pair.connect(bob).approve(await router.getAddress(), bobLp);

    const bobTokenABefore = await tokenA.balanceOf(bob.address);
    const bobTokenBBefore = await tokenB.balanceOf(bob.address);

    await router
      .connect(bob)
      .removeLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        bobLp,
        0,
        0,
        bob.address,
        deadline,
      );

    const tokenAGained = (await tokenA.balanceOf(bob.address)) - bobTokenABefore;
    const tokenBGained = (await tokenB.balanceOf(bob.address)) - bobTokenBBefore;

    // THE SECURITY PROPERTY: a later depositor must never come out with LESS
    // than they put in. A donation by the first depositor must not be able to
    // socialise a loss onto the victim.
    expect(tokenAGained).to.be.greaterThanOrEqual(deposit);
    expect(tokenBGained).to.be.greaterThanOrEqual(deposit);

    // And the donor must be the one who absorbs the loss: the attacker
    // cannot extract value from the victim's deposit.
    const attackerLp = await pair.balanceOf(owner.address);
    await pair.connect(owner).approve(await router.getAddress(), attackerLp);
    const ownerTokenABefore = await tokenA.balanceOf(owner.address);
    const ownerTokenBBefore = await tokenB.balanceOf(owner.address);

    await router
      .connect(owner)
      .removeLiquidity(
        await tokenA.getAddress(),
        await tokenB.getAddress(),
        attackerLp,
        0,
        0,
        owner.address,
        deadline,
      );

    const ownerTokenAAfter = await tokenA.balanceOf(owner.address);
    const ownerTokenBAfter = await tokenB.balanceOf(owner.address);

    // The attacker put in `small` of each token and donated `donation` of
    // token A. They must not come out ahead.
    expect(ownerTokenAAfter - ownerTokenABefore).to.be.lessThan(small + donation);
    expect(ownerTokenBAfter - ownerTokenBBefore).to.be.lessThanOrEqual(small);
  });
});
