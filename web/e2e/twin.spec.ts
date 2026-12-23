import { existsSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { interceptBackend } from "./fixtures";

/**
 * The whole way through the factory twin, with the real Rust engine as WebAssembly: scan
 * a made-up workshop, put its size right, choose robots, watch them work. There is no
 * API server here, so the page must fall back to the engine in the browser and say so.
 */
const ENGINE = "public/twin/engine.js";

test.use({
  // CI machines have no graphics card.
  launchOptions: {
    args: ["--use-angle=swiftshader", "--use-gl=angle", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist"],
    executablePath: process.env.CHROMIUM_PATH || undefined,
  },
  contextOptions: { reducedMotion: "reduce" },
});

for (const [name, viewport] of [["desktop", { width: 1280, height: 800 }], ["phone", { width: 390, height: 844 }]] as const) {
  test(`factory twin, from the scan to a running shift, on a ${name}`, async ({ page }, info) => {
    test.skip(!existsSync(ENGINE), `${ENGINE} is missing. Build it with: npm run twin:engine`);
    test.setTimeout(240_000);
    const errors: string[] = [];
    page.on("pageerror", (e) => errors.push(e.message));
    interceptBackend(page);
    await page.setViewportSize(viewport);
    await page.goto("/twin");
    await expect(page.getByText("works everything out on your own device")).toBeVisible({ timeout: 30_000 });

    await page.getByTestId("demo-workshop").click();
    await expect(page.getByRole("heading", { name: /^I found \d+ things on the floor/ })).toBeVisible({ timeout: 90_000 });
    await expect(page.getByText("Made-up factory", { exact: true })).toBeVisible();
    await page.getByRole("button", { name: "Check the sizes" }).click();

    // As scanned, the hall is too long. Robots stay locked until a tape has put it right.
    await expect(page.getByRole("heading", { name: /I make the hall 11\.\d m long/ })).toBeVisible();
    await expect(page.getByRole("button", { name: "Robots" })).toBeDisabled();
    await page.getByLabel("Or I measured it:").fill("10 m");
    await page.getByRole("button", { name: "Use it" }).click();
    await expect(page.getByRole("heading", { name: /I make the hall (7\.9|8\.0)\d m wide/ })).toBeVisible({ timeout: 30_000 });
    await page.screenshot({ path: info.outputPath("sizes.png") });
    await page.getByTestId("read-tape").click();
    await page.getByTestId("to-robots").click({ timeout: 30_000 });

    await expect(page.getByRole("heading", { name: /Robots can take over \d+ % of the work/ })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByText("without any people is not possible")).toBeVisible();
    await page.screenshot({ path: info.outputPath("robots.png") });

    await page.getByTestId("to-run").click();
    const clock = page.getByTestId("clock");
    await expect(clock).not.toHaveText("0:00", { timeout: 60_000 });
    await page.getByRole("button", { name: "16x" }).click();
    await expect(page.getByTestId("stacked")).not.toHaveText("0", { timeout: 60_000 });
    await expect(page.getByTestId("shift-result")).toBeVisible({ timeout: 90_000 });
    await page.screenshot({ path: info.outputPath("run.png") });

    // The robots in the scene really move: more frames are drawn, and the clock goes on.
    const frames = () => page.evaluate(() => (window as unknown as { __twin: { director: { stage: { stats: { frames: number } } } } }).__twin.director.stage.stats.frames);
    const [before, then] = [await frames(), await clock.textContent()];
    await expect.poll(frames, { timeout: 30_000 }).toBeGreaterThan(before + 2);
    await expect(clock).not.toHaveText(then ?? "");
    expect(errors).toEqual([]);
  });
}

test("factory twin from a photo: marks, checks, work, robots", async ({ page }, info) => {
  test.skip(!existsSync(ENGINE), `${ENGINE} is missing. Build it with: npm run twin:engine`);
  test.setTimeout(120_000);
  interceptBackend(page);
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/twin");
  await page.getByTestId("own-photo").click({ timeout: 30_000 });
  await expect(page.getByText("The photo never leaves this device.")).toBeVisible();
  await page.getByTestId("sample-photo").click();

  // One corner by hand, taken back, and then the marks that belong to the sample.
  await page.getByTestId("photo").click({ position: { x: 200, y: 200 } });
  await expect(page.getByRole("heading", { name: "Go round. Tap the second corner." })).toBeVisible();
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(page.getByRole("heading", { name: "Tap the first corner of the taped rectangle." })).toBeVisible();
  for (const next of ["mark-next", "mark-next", "measure"]) {
    await page.getByTestId("show-me").click();
    if (next === "measure") await page.screenshot({ path: info.outputPath("marks.png") });
    await page.getByTestId(next).click();
  }

  // The rig in the made-up photo is 1.70 m high.
  await expect(page.getByRole("heading", { name: /I make the leak test rig 1\.(69|70|71) m high/ })).toBeVisible({ timeout: 30_000 });
  await page.getByTestId("read-tape").click();
  // A height alone can't show a taped side that was typed wrong, so the floor is asked too.
  await expect(page.getByText("Now check one length along the floor:")).toBeVisible();
  await page.getByTestId("read-tape").click();
  await page.getByTestId("to-work").click();
  await page.getByLabel("What is moved?").fill("purifiers");
  await page.getByTestId("work-done").click();
  await expect(page.getByRole("button", { name: "Carry purifiers from the leak test rig to the packing table" })).toBeVisible({ timeout: 30_000 });
  await expect(page.getByRole("heading", { name: /Robots can take over \d+ % of the work/ })).toBeVisible();
  await page.screenshot({ path: info.outputPath("robots.png") });
});
