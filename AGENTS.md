# Keymaster

## Where the full rules are

This file holds only what every change needs. The detailed rules, gotchas and feature notes that used to be here were moved word for word to [`docs/agents/`](docs/agents/README.md) on 2026-12-15; they still apply. **Before you change a feature, search `docs/agents/` for the feature, file or function you are touching and read what it says.** New detailed rules go there too, as numbered rules in `docs/agents/rules/` with a line in [the index](docs/agents/README.md); keep this file under 16,000 characters (CI checks it, `docs/REPOSITORY_STANDARDS.md` section 5).

## Standing release rules

Follow the [shared release standard](https://github.com/TechSavageWorks/.github/blob/main/docs/CROSS_AGENT_HANDOFF.md#standing-release-rules) for every release. Where this app ships on Windows, build, validate, sign as required, publish, and verify its Windows release before starting the related README, tour, screenshots, or demo. Required release metadata stays in the release path. For apps without a Windows deliverable, ship the primary deliverable first.

Reduce runner wait, reuse only matching verified results, cache pinned dependencies and compiler outputs where safe, and run independent work in parallel. Aim for 5–8 minutes from release start to verified publication where feasible, without skipping required tests, signing, or platform checks.

A browser app that cuts 3D-printable sculptures and figures into pieces and adds alignment keys (pegs, dowel holes, magnet pockets) so the pieces line up when glued. Users are artists and hobbyists, not engineers. The bar is "feels like a polished tool," not "technically works."

## Layout

- `src/core.js`: geometry engine. Pure JavaScript, **no dependencies, no DOM, no three.js**. Parsing, welding, plane sections, capping, keys, connected components, STL and ZIP writing.
- `src/app.js`: the interface. three.js r147 (UMD builds from jsDelivr), viewport, cut gizmo, live preview, parts list, inspector, undo, export.
- `src/template.html`: markup and all CSS.
- `tools/build.py`: inlines `core.js` and `app.js` into `template.html` to produce `index.html` (the shipped single file) and `tests/test.html`.
- `tests/core.test.js`: geometry tests (Node). `tests/ui_test.py`: interface tests (Playwright, using `tests/mock-three.js` as a three.js stand-in).
- `tools/sculpt_check.js`: sweeps hundreds of cuts through real model files and reports any part that isn't sealed (repairing an open model first, as the app's Repair surface would).

## Commands

```
node tests/core.test.js        # geometry
python3 tools/build.py         # rebuild index.html after any change in src/
python3 tests/ui_test.py       # interface (needs: pip install playwright && python -m playwright install chromium)
```

Always rebuild and commit `index.html` with any `src/` change. CI fails if it is stale.

## Rules that must not break

1. **Every exported part is a closed, correctly oriented solid.** Any change to cutting, capping, keys or repair needs a test in `core.test.js` that checks `edgeReport(...).closed` and positive volume, plus a volume-conservation check where it applies.
2. **Units are millimeters** everywhere. Clearances are per side.
3. **`core.js` stays dependency-free** so it can move into a Web Worker unchanged.
4. **Models never leave the browser.** No uploads, analytics, or network calls besides the pinned script and font CDNs.
5. The published page has a strict content policy: scripts only from cdnjs, `cdn.jsdelivr.net/npm`, `cdn.tailwindcss.com` and `code.jquery.com`, pinned to exact versions at least two weeks old. No other network requests.
6. File saving goes through the `downloads` capability when present (ZIP only; STL alone is not an allowed extension there), with a plain link fallback.

## How the cut works (read before touching `cutMesh`)

The plane is a frame `{o, n, u, v}` with `u × v = n`. Key positions are 2D `(x, y)` in that frame, which is the same as the cut plane object's local space in the app. `computeSection` nudges the plane by a tiny amount if any vertex sits on it, chains crossing segments into loops, and `buildRegions` nests loops into areas (outer plus holes). Each side gets its own copy of the section vertices; caps are triangulated with the built-in earcut and then `fixTJunctions` re-inserts any ring points earcut dropped, so cap edges always match the side walls. Skipped areas leave their crossing triangles whole, which is how "leave this area joined" works. Shells the cut never touched (eyes, inner voids) are merged into the piece that contains them.

**Real sculpts are messy, so the cap has several safety layers** (each found on real figure files, each with a test):
- `prepareMesh` drops loose specks (`removeSpecks`: shells under 0.001 mm³ and 0.5 mm, such as a triangle stored back to back with itself).
- `buildSection` moves the plane, by a few microns at most, to the middle of the widest gap among nearby vertices, so no section points crowd together beyond float32 precision.
- `buildRegions` nests by direction, not just depth. An opposite-running loop inside an outline is a hole. A same-running one is an overlapping inner solid (`nested`: its own cap, an obstacle for keys, never keyed). A lone backwards loop is a void speck (`inverted`: capped facing the other way, never shown or keyed).
- `untangledRing` snips microscopic self-crossing folds out of the outline before earcut. Microscopic holes skip earcut entirely.
- `fixTJunctions`, `splitThroughPoints` and `patchCap` then make the cap meet every ring edge exactly. `patchCap` orients by topology, because the leftovers are often zero-width slivers.
- `cutMesh` checks that every part is closed and, if not, retries a hundredth of a millimetre or so either side (`cutOnce`). If every retry fails it throws a plain-language error rather than export an open part.

Before merging any change to sectioning, capping or keys, run `node tools/sculpt_check.js <model files>` on real sculpts as well as the tests (`MIN_WALL=1.2 CURVED=1` adds the printability rules and curved cuts along every region line). Never commit model files; they are usually someone else's work. `tests/fixtures/sculpt-outlines.json` holds just a few 2D cut outlines that once failed.

Key outlines come from `keyProfile(shape, r, d, angle, res)`. A socket is the peg outline grown by the clearance `d` (never scaled), and the vertex count depends only on `shape` and `res`, so tapered top and bottom rings pair up. **Every key shape must be star-shaped around its centre**: the cap fans and the wall orientation in `cutMesh` and `makePin` rely on it, and `core.test.js` checks it. Peg taper is a percentage (`cfg.taper`, 0 to 100, where the old `true` means 20); the tip never shrinks below 2% of the width so it stays a real outline. A matching socket grows by `spec.cs = c·√(1+slope²)` so the gap holds at right angles to the sloping wall. Use `spec.cs`, not `spec.c`, for anything socket-sized. Each key may carry its own settings in `key.o` (any of `KEY_OVERRIDES`: shape, diameter, length, clearance, taper, taperSocket, turn, align); the key type and peg side stay global. Merge them with `keyCfg(cfg, key)` and size anything for that key from `keyGeometrySpec(keyCfg(...))`. `evaluateKeys` checks a custom key at its own depths via `depthFor`, which sections them once and caches them on the analysis. Keep `key.o` when moving or flipping keys. By default keys are sized to fit each area (`cfg.sizeMode: 'auto'`): `autoFitKeys` tries `sizeLadder(cfg)` from the Largest setting down to the Smallest (pegs 1.2× as long as wide, dowel pins 2.5×, magnets from standard disc sizes), keeps each key to at most half the area's width so walls stay sturdy, and stores the chosen size in `key.a`, which `keyCfg` applies under `key.o`. `PRINTERS` holds the resin and filament presets (smallest key, gap, wall) that the model panel's Printer choice applies. The Largest key (`cfg.diameter`, the top of the ladder) follows the model's size (`fitKeySizeToModel`: 3.5% of the longest side, 5 to 15 mm, as kits of that size use) when a model is opened or scaled, until it is set by hand (`cfg.sizeByHand`): on a figure scaled to 300 mm a 5 mm peg was a dot. `KEY_SIZES` goes up to 15. `autoPlaceKeys` searches a grid, then, for any area where nothing fit, searches finer around its nearest misses (ranked by `slack`, how far a spot is from passing the check that stopped it), because thick walls or long shapes can leave a valid strip narrower than the grid. It returns the areas still without a key in `keys.empty`, with the reason, and the interface names them. Fit checks for non-round shapes use `footprintClear`, which follows the real outline. `splitThroughPoints` repairs cap edges that earcut runs straight past ring points, which happens when straight socket sides line up.

## Versions

`VERSION` holds the version shown next to the app's name, with a short build code that `tools/build.py` works out from the sources (the same sources always give the same code). **Bump `VERSION` in every pull request** (1.14 to 1.15 and so on), so the owner can refresh the live page and see the new version has arrived.

## Repository standards

Keymaster follows the shared TechSavage1989 standard in `docs/REPOSITORY_STANDARDS.md` (the same file in every app repository), which every AI tool reads through `AGENTS.md`. In short: the README keeps the standard centered header and section order and is updated with any user-visible change; screenshots are real captures with fictional data in `docs/images/` (`hero.png` + kebab-case names) and are recaptured in the same pull request when a UI change makes them stale; nothing built or private is committed except `index.html`, which must be rebuilt; branches are short-lived (`feat/`, `fix/`, `docs/`, `chore/`) and deleted after merging. Where this file differs from the standard (for example, bumping `VERSION` in every pull request, including documentation-only ones), this file wins.

## Cloud agent handoffs

For Claude Code and Codex Cloud, follow the [shared handoff standard](https://github.com/TechSavageWorks/.github/blob/main/docs/CROSS_AGENT_HANDOFF.md). Record approved project scope in the issue or draft PR before editing. Push small, reviewed checkpoints during the work and before long builds; include actual test results, blockers, and the next step. Have one writer per task branch, and preserve this repository’s existing release rules. The GitHub checkpoint captures pushed work only.

## Working style

- Small, focused pull requests, one roadmap item each, with tests. **The owner has asked that pull requests be merged as soon as CI is green, without waiting for a go-ahead** (said on 2 Nov 2026: "merge without my consent in the future").
- When a change is visual, describe what to look at in the PR so the owner can check it on the live page.
- See `ROADMAP.md` for what's next.
