# Shado operator dashboard (`web/`)

Next.js 15 dashboard for the Shado engine: Live ops (`/dashboard`), Corrections (`/audit`), Reports (`/reports/[date]`), Review, ROI editor (`/settings/rois`) and RL knobs (`/settings/policy`).

REST calls go through Next rewrites to `SHADO_API_URL` (default `http://localhost:8080`, see `next.config.ts`); live data arrives over the `/ws/live` WebSocket. Without the Rust backend (`cargo run -p api-server` from the repo root) the pages load but show empty or "reconnecting" states. Note that the backend does not yet run the counting pipeline (the vision detector is a mock; see the root README), so live zone counts stay at 0 unless events are published by tests or fixtures.

```bash
npm ci
npm run dev          # http://localhost:3000
npm test             # vitest unit tests (jsdom)
npm run typecheck
npm run lint
npm run build
```

`e2e/` holds Playwright tests that intercept the backend with fixtures (`e2e/fixtures.ts`); they need a Playwright browser installed locally.
