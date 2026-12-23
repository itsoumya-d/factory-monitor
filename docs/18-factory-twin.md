# 18 — Factory twin: scan a factory, choose robots, watch them work

Status: **works in simulation.** No real factory has been measured with it and no
real robot has run its programs.

## What it does

1. **Scan.** The owner takes photos and taps marks on them: a taped rectangle on the
   floor, the clear floor, and the corners of each machine. Out comes a 3D map with
   machines, heights and the gaps between them.
2. **Check the sizes.** The map is not used for anything until the owner has taped the
   lengths it asks for. A length that does not fit the others blocks the plan.
3. **Robots.** For each job it tries 22 real robots against the measured gaps, the
   load, the reach, the floor and the battery. It says why each one fits or not, how
   hard it has to pull or lift, what power it needs, where chargers can go, and what
   stays with people. Where a robot of its own would do better, it designs one (a lift
   cart, or an arm on a lifting column) and writes a URDF file for an engineer.
4. **Run it.** Each robot gets a program. Programs are checked and then simulated for a
   shift, with people walking about. The built-in planner writes them, or Claude does.
   A program is kept only if it passes.

## What cameras and Wi-Fi can and can't measure

| Source | Good for | Not good for |
|---|---|---|
| Photo with taped marks | Gaps to 6-11 cm in a 10 x 8 m workshop, 11-46 cm in a 24 x 16 m plant (simulated photos) | Lenses that bend straight lines, unless straightened first |
| Learned depth from one camera | Rough shape | Sizes: 5-20 % off, often more. Not used for planning without a tape |
| Wi-Fi | Whether somebody is there, and coverage along a robot's way | Heights and gaps. At 20 MHz, one range step is 7.5 m |

So the sizes come from a tape and the shape comes from the camera. Each photo needs one
taped length in each direction of the floor, because a taped side that was typed wrong
stretches its photo one way only.

Robots plan with the lower end of each size's error, not with its middle.

## The parts

| Crate | Job |
|---|---|
| `site-scan` | Photos or depth to a map, and the session that asks for sizes. `ConfirmedLayout` can only be made by `ScanSession::finalise` |
| `robot-planner` | `propose(&ConfirmedLayout, &SiteBrief, &[RobotSpec]) -> Proposal`. Robot data with sources in `data/robot-catalogue.json` |
| `robot-programs` | Plans as JSON, checks, simulator, exports to VDA 5050, Nav2 behaviour trees and URScript |
| `factory-twin` | All of it behind `Twin::call(method, params)`, and `shado-twin mcp` for Claude |
| `twin-wasm` | The same engine in the browser |
| `web/src/twin` | The 3D page. It asks the server, or the engine in the browser when there is none |

`POST /api/v1/twin/{method}` answers `{"ok": ...}` or `{"error": "a sentence for the owner"}`.
With `SHADO_TWIN_FILE` set, the server and `shado-twin mcp --site` work on the same site.

## How Claude writes a program

`program_briefing` gives Claude the job, the robots that fit, the places it may use, the
step language and the rules. `try_program` checks its plan and simulates a shift, and
the findings say what to mend. Claude can't mark a size as confirmed, can't keep a
program that fails, and can't move a robot.

## Rules it follows, and assumptions

- People share the aisles unless the brief says otherwise. A robot's lane then needs
  0.5 m on each side (ISO 3691-4), and it drives at 0.3 m/s where there is less.
- A robot stops when somebody is in its way or within 0.35 m beside it. In the simulated
  days, nobody came closer than 0.28 m to a robot that was moving.
- An arm next to people moves at 0.25 m/s. Where that is too slow for the job, the
  findings say that it needs a fence or a scanner.
- No robot may park in an emergency exit. A door counts as one until somebody says that
  it isn't.
- Batteries are judged over the whole working day at 80 % of their first capacity.

What the simulation can't tell is in `robot_programs::sim::LIMITS` and on the page.
It is not a risk assessment. Before a real robot runs anything, somebody qualified has to
assess the site (ISO 10218, ISO 3691-4 and the local law) and release the program.

## Can a factory run without people?

Not honestly, today. On the made-up sites, robots can take 13 % of the handling minutes
in a small workshop, 59 % in a bottling plant and 54 % in a large plant. Changing over
machines, repairs, quality judgement and odd jobs stay with people. Stacking cases on
pallets is usually the best first job for a robot.

## Try it

    SHADO_TWIN_FILE=site.json cargo run --release -p api-server
    cd web && npm run dev                          # http://localhost:3000/twin

    cargo test -p site-scan -p robot-planner -p robot-programs -p factory-twin
    cargo test --release -p robot-programs -- --ignored     # whole days, all sites

    cd web && node scripts/build-twin-demo.mjs     # one page without a server, in dist-twin/
