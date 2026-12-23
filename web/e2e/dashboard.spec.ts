import { expect, test } from "@playwright/test";
import { interceptBackend } from "./fixtures";

test("dashboard shell: nav, headline counters and dead-WS honest chip", async ({ page }) => {
  interceptBackend(page);
  await page.goto("/dashboard");

  // App chrome. The zone cards render their own <header> elements, so scope
  // the assertions to the app shell's header, which comes first in the DOM.
  const chrome = page.locator("header").first();
  await expect(chrome).toContainText("Shado");
  await expect(chrome).toContainText("Live ops");
  await expect(chrome).toContainText("Review");
  await expect(chrome).toContainText("ROI editor");

  // No WS backend → the connection chip must say reconnecting, not live.
  await expect(page.getByTestId("conn-state")).toContainText("reconnecting", {
    timeout: 30_000,
  });

  await page.screenshot({ path: "e2e/__screenshots__/dashboard.png", fullPage: true });
});
