import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import DashboardPage from "@/app/dashboard/page";
import { useLive } from "@/lib/live";

afterEach(cleanup);

describe("dashboard placeholder zones", () => {
  beforeEach(() => {
    useLive.api.store.setState((s) => ({ ...s, counts: new Map() }));
  });

  it("renders the three placeholder zone cards before any event arrives", async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <DashboardPage />
      </QueryClientProvider>,
    );
    await waitFor(() => expect(screen.getAllByTestId("zone-card")).toHaveLength(3));
    const names = screen.getAllByTestId("zone-card").map((c) => c.querySelector("h3")?.textContent);
    expect(names).toEqual(["line_1", "line_2", "dock_gate"]);
  });

  it("peek() reads a zone without mutating the store", () => {
    const before = useLive.api.store.getState().counts;
    expect(useLive.api.store.getState().peek("line_9")).toBeNull();
    expect(before.size).toBe(0);
    expect(useLive.api.store.getState().counts.has("line_9")).toBe(false);
  });
});
