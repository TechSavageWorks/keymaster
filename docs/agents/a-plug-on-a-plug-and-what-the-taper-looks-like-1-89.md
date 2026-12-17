# A plug on a plug, and what the taper looks like (1.89)

Moved word for word from `AGENTS.md` on 2026-12-15 so `AGENTS.md` stays short enough for every agent to load whole. These rules still apply. The short working rules are in [`AGENTS.md`](../../AGENTS.md); every moved section is listed in [the index](README.md).

## A plug on a plug, and what the taper looks like (1.89)

The owner, after 1.88, at Extrude 1, Taper 20, Extra key Plug: "it doesn't seem like the extruded bit is tapered at all". Measured on the page's own cut (`lean.js` in the scratchpad: the share of wall area by lean from the frame normal), the walls do lean: mostly 20 to 30° at Taper 20, mostly under 5° at Taper 0. What the owner sees is the end: the shoulder under the capelet holds a column only about 10 mm deep on its outer side, so the floor can't stay level there and climbs, and with Extrude 1 the plug stands only 1 mm proud where the line is highest, so the end reads as a slanted face. And with Plug as the extra key at 10° or more, the plug on the floor came away whole as a 29 cm³ slab of new faces joined to neither piece.
- **The extrusion is the plug**: `planJoints` plans no second plug on a line whose face is a plug (`an.curved.sunk.column`; `per.extruded`), and `noKeysText` counts such a line as jointed.
- **Joints never make a piece of their own**: `planPickPieces`'s crumb test also drops the joints when a piece holds no point of the model's surface (`onlyNew`).
- The pick says "The cut is extruded up to N mm into the other piece, tapered N°", or that there's no room to extrude it.
- Tested: Plug on the saddle cylinder's 20° plug gives two sealed pieces and no second plug.
