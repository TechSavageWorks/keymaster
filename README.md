<h1 align="center">Keymaster</h1>

<p align="center"><b>Cut 3D-printable sculptures and figures into pieces, with keys that line the pieces up when you glue them.</b></p>

<p align="center">
  <img src="https://img.shields.io/badge/runs%20in-your%20browser-0b1f43" alt="Runs in your browser">
  <img src="https://img.shields.io/badge/opens-STL%20%7C%20OBJ%20%7C%203MF%20%7C%20STEP-0b1f43" alt="Opens STL, OBJ, 3MF and STEP">
  <img src="https://img.shields.io/badge/models-never%20uploaded-ff8b17" alt="Models never leave the browser">
</p>

<p align="center">
  <a href="https://keymaster.techsavage3d.com">Open the app</a> · <a href="#getting-started">Get started</a> · <a href="#features">Features</a> · <a href="#screenshots">Screenshots</a> · <a href="#updates-and-settings">Updates</a> · <a href="#development">Development</a>
</p>

<p align="center">
  <img src="docs/images/hero.png" width="900" alt="Keymaster main window">
</p>

## Features

For artists and hobbyists who print sculptures and figures too big or too detailed to print in one piece, and want parts that line up when glued.

<table>
  <tr>
    <td width="33%" valign="top"><h3>🧩 Pick parts</h3>Click a head, an arm or a prop, brush an area, or draw a line, and Keymaster finds the part's outline.</td>
    <td width="33%" valign="top"><h3>✂️ Cut cleanly</h3>Flat or curved cuts with a live preview, suggested cut spots, and splits that fit your printer bed.</td>
    <td width="33%" valign="top"><h3>🔑 Keys that fit</h3>Pegs, dowel holes, magnet pockets, block keys and plugs, sized to each area and shaped so they can't turn.</td>
  </tr>
  <tr>
    <td valign="top"><h3>✅ Checked before you cut</h3>Thin walls, knife edges and pieces that would hook together are flagged, with the reason.</td>
    <td valign="top"><h3>🛠️ Model tools</h3>Repair, sculpt, Boolean, shapes, reduce detail, inlay cuts and numbered joints.</td>
    <td valign="top"><h3>🔒 Stays on your computer</h3>Runs in your browser; models are never uploaded. Export STLs in a ZIP, one 3MF, or an assembly sheet.</td>
  </tr>
</table>

### Pick parts and regions

- **One tool to pick with.** Regions and Paint are one tool: pick by clicking a part or section, or by brushing (with Fill, a dab picks the whole part or section under it).
- **Parts and Sections.** Parts are whole parts of the figure (a limb, a head, armour, a book, a weapon, a base); Sections are the smaller pieces within each part, split where a border or a fold runs across it, and a section never runs into another part.
- **The same parts at any size.** Regions come from the model's shape, never its size: scaling the model evenly (to 1000%, or down to a miniature) gives exactly the same regions, triangle for triangle, and only the keys follow the real millimetres. Turning, stretching one axis, sculpting or reducing works the regions out afresh.
- **A made object keeps all of its pieces.** Small bits of a prop that the grouping puts elsewhere (a lip under a book's cover, flush with the robe) go back to the prop when they lie on its outline facing out; a hand or a cuff resting on it, which faces into it, stays its own.
- **A made object owns the surface it lies flush with.** A book's recessed page block ran on into the robe it rested against with no crease between them, so a pick of the book's underside, in Parts, Sections or Paint with Fill, took a strip of robe with it. Now a made object is worked out as one shape (its covers, straps and page block, a millimetre or two apart), and the surface round it that lies on that shape is the object's: the book picks whole, the robe beside it picks without the book, and the hand on it picks alone. With Fill on, a click paints exactly the region shown, so nothing shut in between two regions comes along as a hole.
- **Made parts and sculpted parts kept apart.** Keymaster reads the mesh itself: a book, a sword, a crucifix or a buckle made in CAD has long thin triangles across flat panels, cloth and skin have even ones. Such a prop is a part of its own from the start, and the rest of the figure is grouped as it was in 1.70: by thickness and by creases, into a hand, a cuff, an arm, a coat, a skirt, a shoe. A click on the hand picks the hand. Drawn cut lines slice through the faces exactly where you drew them (Slice drawn lines, on by default), and the smoothed cut line of a picked region is pinned to every sharp crease and every hard-to-organic edge along its outline, so a book on a robe comes off without a strip of robe.
- **Hard parts stand apart.** Where a made object (a book, a buckle, a crucifix, a base) meets cloth or skin, Sections and Parts put a border, and the Section size slider goes from a few large sections to many small ones.
- **Parts that stop where they should.** A hand resting on a book, a book against a robe, a plate on an arm: where two parts meet at a clear crease they stay apart at Balanced and Fine, however small one of them is, so a click or a Fill takes just the part you meant.
- **Regions that stay put.** A piece left by a cut keeps the regions it had before, so the next click picks the same sleeve or hand as on the whole figure; narrow tongues of a region that poke into its neighbour are trimmed off.
- **Picks that keep up.** Switch Find or Detail and your pick stays, so you can pick big parts at Balanced and add details at Fine. Shift-click a little bump the parts missed (a spike of a shoulder plate in the chest) to add just that bump, and holes the pick closes round fill themselves.
- **Fill gaps.** Under any pick (regions, a box, paint or a line), **Fill gaps** completes it: the narrow channels between the picked pieces and every patch they surround are filled, so it comes off as one clean piece. A piece pushed into another, like a kit's head in its body, is picked whole and separated as it is. The exploded view stays the same in every tool.
- **Fast to pick.** Finding a figure's parts takes a few seconds even on a 350,000-triangle sculpt, a picked region lights up at once, and you can press the cut button straight away: it cuts as soon as the background check passes.
- **Picks never freeze the view.** Picking a region or a line shows its outline at once and checks the cut, its keys and the printability rules in the background (a few seconds on a 350,000-triangle figure), while the view keeps turning. **Box select** (the dashed box button, B, or Ctrl-drag) picks every region in a box, chooses several parts at once with the Select tool (to export, hide or remove them together), or ticks loose pieces; Shift adds. The picked regions show in a strong amber with the rest of the part dimmed, and **Detail** (Big, Balanced, Fine) sets how finely a figure is split into parts.
- **Brush modes.** Surface follows connected faces; Sphere reaches layers behind, for clothing over a body, and shows as a see-through ball so you can see what it covers; a slider beside the brush box sizes it; Fill paints a whole region with a click; Snap to borders lands a rough stroke on the regions' edges; [ and ] size the brush.
- **Isolate.** Paint the area you want to work in and press Isolate: the rest of the model leaves the screen and stops catching the brush and clicks, so you can paint a cut on a layered sculpt without touching what's behind it.
- **Parts by form.** The region under the pointer lights up, and the panel says how much of the surface it is, so you know what a click will pick. A region that is a loose piece is separated as it is, with no cut and no keys. Regions find the figure's parts by the thickness of the solid under the surface: a head, each arm and leg, a torso, a weapon, each its own region, outlined and ready to split off with one click, with a slider for how different two parts must be. **Sections** is still there for cloth, collars and cuffs.
- **Surface regions.** The Regions tool outlines the chosen part's parts with soft, smooth lines: by **Parts**, which tells arms, legs, a head, feet, a base, a tool in hand, a hat or a shirt from pants by the thickness under the surface together with the creases between them, keeping only borders a real part boundary would have (a valley, a step in thickness, a narrowing); or by **Sections**, split where the surface folds inward, like ZBrush polygroups. The parts are found in the background, so the view keeps turning while they load, and the cut plane is out of the way at once. The part keeps its own colour, the region under the pointer lights up, and a picked region shows in the cut colour. Every piece a cut makes gets a colour of its own. **Click a region**, such as an arm or a hat, and **Split off this region** cuts along its whole outline, however many lines that is, giving sealed pieces with keys or a plug on every cut face. Or click a dark border line that goes all the way round, such as a sleeve hem, and **Cut along this line** cuts there alone. **Shift-click** adds more (a Shift-click further along a limb fills in the regions between, and loose pieces that touch, like a hand pushed into its cuff, come off as one part): several regions come off as one piece (a face, hair and collar as one head), and several lines are cut together (a wrist and where the hand meets what it holds). **Paint an area** with a brush, the way you'd select faces in Meshmixer or ZBrush (the circle on the surface is the brush, faces show while you paint), grow, shrink or tidy it, and **Split off painted area**; a painted area always comes off. **Draw a cut line** and click points on the part to draw your own line along the surface. The cut face is **sunk** into the bigger piece by a millimetre (your choice, 0 turns it off), with a wall down from the line, so the piece you split off keeps its thickness right to its edge and seats into a matching recess, the way kit parts do. Keys and plugs show in blue as soon as they are placed, while the cut is still being checked. **Smooth jagged lines** (on by default) re-routes a region's wandering outline into a smooth curve and eases its points, so the cut edge and the sunk face come out smooth and the pieces slide together; loose pieces inside a pick (a hand and cuff that are separate in the file) come off with it. Keys go on however much the line bends: each one stands straight on the curved face, sticks its full length into the other piece from the highest point of its base, and is checked for solid under it so it can't snap off. The cut face itself is drawn as a fine, smooth surface that follows the line, not a few big facets, so curved joints look as clean as flat ones.

### Cut

- **Limbs end at the joint.** At Balanced a sleeve or a leg stays a part of its own, and splitting it off cuts flat across the limb where it meets the body, so a cape or a cuff above it isn't cut into thin flaps.
- **Cuts that slice clean.** A region or a painted area is cut along a smooth curve through the model's triangles, not along their edges, so the rim of the cut face and its sunk wall come out even, with no teeth or tiny points, and the pieces slide together. After every cut, Keymaster checks that no piece is left too thin behind its cut face to print. A painted area is cut exactly where it is painted; only a limb picked with a click gets a flat end across it, and that end never runs through a shoulder pad or cape beside the limb. With **Extrude** on, a curved cut goes from its edge straight into the other piece to a flat floor, its sides leaning in by the **Taper**, so a piece like an arm ends in a solid tapered plug that seats in a socket, with no thin or sharp rim; **Extra key** puts pegs, dowels, magnets, a plug or nothing on its end. The plug's end is always one flat face, and the plug shows in blue before you cut. **Rotate** turns the whole model with rings, as in other 3D apps.
- **Draw a stroke, get a cut.** In the Draw tool, drag a line across a limb, a neck or a tail (a dashed line follows the pointer): Keymaster finds the narrowest ring round the part under the line and slices the surface along that plane exactly, through the faces, so the cut is a clean ring with no steps, and picks it with keys and checks, ready to cut. Shift-drag adds another. Separate picked pieces each show in a colour of their own; picks that touch share one.
- **The cut shows on the model.** Where the plane crosses the model, the cut's outline is drawn on the surface in the cut's yellow, seen from any side, like the ring in ModelSplitter; the tilt rings sit slim and quiet until you hover one. An axis widget at the top right of the view turns with the model: click its X, Y or Z dot (or the hollow one opposite) to look from that side. Each part in the list has Export and Remove at hand.
- **One row of cut tools.** Select, Plane, Regions, Paint, Draw, Suggest and Fit bed sit in a row at the top of the right panel, each with its own controls under it. Select chooses a part by clicking it with no cut plane in the way; the arrow and the rings only show with the Plane tool; the Joints section folds to a one-line summary when a tool needs the room, and the one yellow button at the foot always does what the tool is ready to do.
- **Live cut preview.** Drag the arrow to slide the cut, and the blue rings or the plane itself to tilt it (Shift for 5° steps or fine control). The toolbar under the view takes an exact position and X, Y and Z angles. Everything fits on one screen, with no scrolling. The cut face appears as a hatched section while you drag, even on dense sculpts.
- **Cut as many times as you need.** Every piece lands in the parts list and can be cut again. Undo and redo cover every step.
- **Move a seam.** Nudge any picked line in or out along the surface by a distance, or replace it with a flat cut through its plane that cuts only that area.
- **Edit a seam.** Any picked line can be turned into handles: drag one along the surface and the line follows, smooth it, and it snaps to region borders.
- **Split to fit the bed.** Too big for your printer? Keymaster works out the straight cuts across X, Y and Z that make every piece fit, shows them on the model, lets you move them or set the counts, and cuts them all at once with keys.
- **Cut across the view.** Drag a straight line across the model on screen and the cut goes through it, straight into the view, the quickest way to place a flat cut.
- **Suggested cuts.** Press **Find cut spots** and Keymaster looks for natural places to cut: narrow points (wrists, ankles, necks), where a limb or an accessory joins the body, surface regions to split off along their outline (an arm, a head, a backpack), seams and panel lines, and separate pieces. Each is judged by the piece it frees and how narrow the cut is, says what it frees, and appears as a lettered pin on the model; click it to put the cut there (the Suggest tool shows no plane until you do). **Split into separate pieces** shows the pieces that don't touch, each in a colour of its own with a tick, and separates the ticked ones; click a piece in the view to tick or untick it. Or press **Cut at a spot** and click where the cut should go round: Keymaster finds the narrowest cut through that spot and cuts just the piece it frees.
- **Split into parts.** One press in the Suggest tool separates any loose pieces, then finds the figure's parts and splits off the ones that make sense as parts (hats, heads, hands, feet, weapons), cleanest first, each along its outline with keys or a plug from your settings and checked for thickness and fit, and shows them spread apart. Recesses and crumbs are never split off, a part that would catch on the body is tried again together with its neighbour, and when nothing comes off along an outline it falls back to a flat cut at a narrow point (a neck, a waist, a limb's root) with keys. Undo puts the model back in one step.
- **Leave areas joined.** When a cut crosses several separate areas, each gets a label in the view. Click a label (or untick the area in the side panel) to keep that area attached, and click it again to cut it.
- **An exploded view that assembles.** The biggest piece stays put and the others come off it the way they would be taken apart: each slides out of its joint first, then moves clear, and a piece carries whatever sits on it (a sleeve carries its hand).
- **See the joint.** Under any pick, **Show: Both | This piece | Other piece** hides one side so you can look at the key or plug and the whole cut face; keys show while you paint, too.

### Keys and plugs

- **Plugs that fit and go together.** With **Extrude**, a piece split off along a region, a painted area or a drawn line ends in a plug that runs from the cut's edge into the other piece, with a flat or evenly deep end and sides that lean in by **Taper**. Where the other piece is too thin for that, the plug is set in from the edge instead. A limb is ended with a flat cut across it. When a piece is held in more than one place, its plugs share the one way it slides on, and a joint that would lock the pieces is left off. After the cut the pieces stand apart so you can see the plug and its socket.
- **Block keys.** By default a piece split off along a seam gets one square block key set in the middle of its cut face, with a matching socket, the way cast kits key their limbs: it can't turn, and the join stays hidden at the seam. A pick that is held in several places can be taken off as separate parts, each with one joint.
- **A joint on every line.** Every cut line big enough for one gets a key: a plug from the cut's edge, a plug set in from it, or a low locating boss whose sides are sloped so it lifts out the one way the pieces part. When several lines are cut together they all slide apart the same way.
- **Keys that can't turn.** No peg or plug is round: pegs are D-shaped and a round plug gets a flat side, so a piece can only go on one way and never twists. The extrusion itself ends with a flat side where it would be round. With Extra key Plug, a smaller plug stands on the end of every extrusion.
- **Keys that fit.** Choose pegs (tapered by any amount, right down to a point, with a hole that matches or stays straight), dowel holes with printable pins, or magnet pockets. Keys come in seven shapes: round, square, hexagon, cross, oval, slot, and a D-shape that only fits one way round. Shaped keys line up with each area's long side, and the fit gap is even all the way round. Keys are placed automatically, and you can click the cut face to add one, drag to move it, or right-click to remove it.
- **Keys sized to fit.** By default each area gets the biggest key that fits, between the Largest and Smallest sizes you set, and never more than half the area's width. Choose **Resin** or **Filament** under Printer (with no part selected) for sizes, gaps and walls that print reliably; resin allows keys down to 1 mm for miniatures. Magnets use standard disc sizes.
- **Plugs.** Choose **Plug** and each area of the cut face gets a plug of its own shape: the face itself, pulled in from the edge by the wall, standing out into a matching pocket in the other piece, the way professional kits join large parts. It goes as deep as fits (up to 10 mm), or a depth you set, with gently sloping sides so it seats easily. Works on flat and curved cuts.
- **Customise any key.** Click a key to give it its own shape, size, length, gap, taper or turn. The other keys keep the general settings.
- **Numbered joints.** Tick Number the joints and every cut engraves the same number on both of its faces, out of the way of the keys, so a kit of many pieces goes together without guessing.

### Checked before you cut

- **No knife-thin edges.** A cut that would leave a blade-thin edge along its rim, or anything thinner than the new **Thinnest piece** setting, is flagged before it is made (you can still cut it anyway).
- **Cuts that print and go together, unless you say otherwise.** Keymaster refuses a cut that would leave a piece thinner than your printer's wall, or pieces that hook round each other, and says why. If you know better, **Cut anyway** makes the cut against the warning.
- **Checked before you cut.** Each key is tested for thin walls and for sockets that would break through the surface. Problem keys turn red and explain why.
- **Every piece prints and goes together.** Keymaster won't make a cut that leaves a sliver thinner than your printer's wall (1.2 mm on filament, 0.8 mm on resin), and says which area is too thin, with a button to leave it joined. It also refuses cuts whose pieces would hook round each other or get caught inside one another, or that would only crack the part without separating it.

### Model tools

- **Size and turn it like any 3D app.** The scale % shows the model's real scale against how it opened; type a width, depth or height in mm with the sizes linked (even scaling) or free (stretch one way); turn it by any angle, freely with the rings, or click a face to lay it flat on the bed.
- **Open STL, OBJ, 3MF or STEP.** A 3MF from your slicer opens with every object placed as it was; a STEP file from CAD is turned into a printable mesh in your browser. Big files are read and repaired in the background, so the page never freezes while they open.
- **Sculpt.** Smooth, inflate (or, with Shift, push in) and flatten the surface with a brush, in any size and strength. Each stroke is one undo step, and a painted area keeps the brush inside it.
- **Boolean.** Join a shape to the model, cut it out, or keep only where they overlap: a base under a figure, a socket for a magnet, a slice off a side, a figure trimmed to a box. The result is sealed and ready to cut, in one undo step.
- **Shapes.** Add a cube, ball, tube, cone or ring with sharp, chamfered or rounded edges, size it, turn it and place it with handles or numbers. A shape is a part like any other: cut it, export it, or join it to the model with Boolean.
- **Your printer, in one pick.** Choose a common printer (Bambu Lab, Prusa, Creality, Elegoo, Anycubic, Phrozen, Formlabs) and the bed size and the filament or resin settings follow; or type your own size. **Start over** brings the model back as it was opened, in one undoable step.
- **Reduce detail.** A dense sculpt can be lightened to a fraction of its triangles while the surface stays within 0.02 mm, so it paints and cuts faster. One undo step puts the detail back.
- **Inlay cut.** Paint round an eye, a gem or a badge, choose a depth and a fit, and Keymaster cuts the pocket and the matching inlay, with a flat base to print on, so the detail prints in another colour and presses back into place.
- **Model tools.** Repair a tangled surface (faces stored twice, parts welded along a seam, patches facing the wrong way, loose slivers, holes), fix inside-out models, turn the model a quarter turn, scale it (including inches to millimeters), and see which parts fit your printer bed.

### Projects and export

- **Projects and export.** Save a project with every part, its joints and your settings, and open it later to carry on. Export the parts as STLs in a ZIP, as one 3MF, or as STLs with an assembly sheet that shows a picture of each piece, the pieces spread apart, and which pieces each joint pairs.
- **Export.** Every part is saved as its own STL, bundled in one ZIP.

### The interface

- **Make room.** Drag the edge of either side panel to resize it (double-click puts it back), and press ? for the list of mouse and keyboard shortcuts.
- **A view worth looking at.** Filmic lighting, a soft shadow under the model, and pieces that keep their own colours; Frame (F) takes in the pieces as they stand when the exploded view is open.
- **Look from any side, light or dark.** A View from list turns the view to the front, back, a side, the top or the bottom of the part, and a sun button in the top bar switches between light and dark.
- **Always at hand.** Turn and scale buttons sit over the view whatever you're doing, and **Show faces** in the view tools shows the mesh's faces instead of a smoothed surface.

## Screenshots

<table>
  <tr>
    <td width="50%" align="center"><b>Surface regions: click the head to split it off along its outline, with a peg</b><br><img src="docs/images/surface-regions.png" alt="Surface regions: click the head to split it off along its outline, with a peg"></td>
    <td width="50%" align="center"><b>Plugs: each area of the cut face stands out into a matching pocket</b><br><img src="docs/images/plugs.png" alt="Plugs: each area of the cut face stands out into a matching pocket"></td>
  </tr>
  <tr>
    <td align="center"><b>Suggest: lettered pins and a list of what each cut frees</b><br><img src="docs/images/suggested-cuts.png" alt="Suggest: lettered pins and a list of what each cut frees"></td>
    <td align="center"><b>Cut pieces with their joints, spread apart in the exploded view</b><br><img src="docs/images/exploded-parts.png" alt="Cut pieces with their joints, spread apart in the exploded view"></td>
  </tr>
</table>

<details>
<summary><b>More screenshots</b></summary>

<table>
  <tr>
    <td width="50%" align="center"><b>Customise any key: one key turned into a hexagon dowel</b><br><img src="docs/images/customise-a-key.png" alt="Customise any key: one key turned into a hexagon dowel"></td>
    <td width="50%" align="center"><b>Checked before you cut: a cut that would leave a sliver is held back, with Cut anyway</b><br><img src="docs/images/too-thin-warning.png" alt="Checked before you cut: a cut that would leave a sliver is held back, with Cut anyway"></td>
  </tr>
  <tr>
    <td align="center"><b>Cut at a spot: the narrowest cut through a clicked point</b><br><img src="docs/images/cut-at-a-spot.png" alt="Cut at a spot: the narrowest cut through a clicked point"></td>
    <td align="center"><b>Shift-click adds the neck, so both regions come off as one piece</b><br><img src="docs/images/regions-shift-click.png" alt="Shift-click adds the neck, so both regions come off as one piece"></td>
  </tr>
  <tr>
    <td align="center"><b>Draw a cut line: clicked points joined along the surface, keys on the curved face</b><br><img src="docs/images/drawn-cut-line.png" alt="Draw a cut line: clicked points joined along the surface, keys on the curved face"></td>
    <td align="center"><b>Edit a seam: the picked line turned into handles to drag and smooth</b><br><img src="docs/images/seam-edit.png" alt="Edit a seam: the picked line turned into handles to drag and smooth"></td>
  </tr>
  <tr>
    <td align="center"><b>Paint an area with the brush, then split off the painted area</b><br><img src="docs/images/painted-area.png" alt="Paint an area with the brush, then split off the painted area"></td>
    <td align="center"><b>Inlay cut: a pocket in the head and the matching inlay, to print in another colour</b><br><img src="docs/images/inlay-cut.png" alt="Inlay cut: a pocket in the head and the matching inlay, to print in another colour"></td>
  </tr>
  <tr>
    <td align="center"><b>Number the joints: ticked in the Joints section before a cut</b><br><img src="docs/images/number-the-joints.png" alt="Number the joints: ticked in the Joints section before a cut"></td>
    <td align="center"><b>The joint number engraved on the cut face</b><br><img src="docs/images/numbered-joints.png" alt="The joint number engraved on the cut face"></td>
  </tr>
  <tr>
    <td align="center"><b>STLs + assembly sheet: a picture of each part, the pieces spread apart, and the parts each joint pairs</b><br><img src="docs/images/assembly-sheet.png" alt="STLs + assembly sheet: a picture of each part, the pieces spread apart, and the parts each joint pairs"></td>
    <td align="center"><b>Split to fit the bed: the straight cuts that make every piece fit your printer</b><br><img src="docs/images/split-to-fit-bed.png" alt="Split to fit the bed: the straight cuts that make every piece fit your printer"></td>
  </tr>
  <tr>
    <td align="center"><b>Shapes: a rounded cube added as a base under the pawn, sized and placed from the panel</b><br><img src="docs/images/shapes-cube.png" alt="Shapes: a rounded cube added as a base under the pawn, sized and placed from the panel"></td>
    <td align="center"><b>A ring on top, with the handles set to turn it</b><br><img src="docs/images/shapes-ring.png" alt="A ring on top, with the handles set to turn it"></td>
  </tr>
  <tr>
    <td align="center"><b>Split into parts: one press takes the pawn apart along its parts, with keys</b><br><img src="docs/images/auto-split.png" alt="Split into parts: one press takes the pawn apart along its parts, with keys"></td>
    <td align="center"><b>Parts by form: the regions panel with Form chosen and the head outlined</b><br><img src="docs/images/surface-regions.png" alt="Parts by form: the regions panel with Form chosen and the head outlined"></td>
  </tr>
  <tr>
    <td align="center"><b>Sculpt: an Inflate stroke raising a bump on the pawn's head</b><br><img src="docs/images/sculpt-inflate.png" alt="Sculpt: an Inflate stroke raising a bump on the pawn's head"></td>
    <td align="center"><b>Flatten pressing the side of the pawn's base flat</b><br><img src="docs/images/sculpt-flatten.png" alt="Flatten pressing the side of the pawn's base flat"></td>
  </tr>
  <tr>
    <td align="center"><b>Boolean: a ball placed against the pawn's head, ready to be cut out</b><br><img src="docs/images/boolean-tool.png" alt="Boolean: a ball placed against the pawn's head, ready to be cut out"></td>
    <td align="center"><b>The ball cut out: a sealed hollow in the head, in one undo step</b><br><img src="docs/images/boolean-cut.png" alt="The ball cut out: a sealed hollow in the head, in one undo step"></td>
  </tr>
  <tr>
    <td align="center"><b>Repair: a tangled model is untangled as it opens</b><br><img src="docs/images/repair-surface.png" alt="Repair: a tangled model is untangled as it opens"></td>
    <td align="center"><b>Reduce detail: the pawn at an eighth of its triangles, still within 0.1 mm</b><br><img src="docs/images/reduce-detail.png" alt="Reduce detail: the pawn at an eighth of its triangles, still within 0.1 mm"></td>
  </tr>
</table>
</details>

## Open the app

Keymaster runs entirely in your browser: **[open Keymaster](https://keymaster.techsavage3d.com)**. Open the page, drop in an STL, OBJ, 3MF or STEP file, and nothing is installed or uploaded.

There is no download or release of the web app. The [releases page](https://github.com/TechSavageWorks/keymaster/releases) holds only the original Python desktop preview (0.x alpha prereleases, kept at the `v0.2.0-alpha.2` tag).

## Requirements

- A current desktop web browser with WebGL. The page loads three.js r147 from jsDelivr, so it needs internet access to open.
- A model file: STL, OBJ, 3MF or STEP.

## Getting started

1. Open the app and choose **Open a model** (STL, OBJ, 3MF or STEP), or drop a file onto the view. **Try the sample** loads a knot to experiment with.
2. Click a part to select it. The cut plane appears through its middle.
3. Drag the arrow to slide the plane and a ring to tilt it, type exact values, or use **Align X/Y/Z** and **To view**. **Flip** swaps the solid and clear halves.
4. Pick a key type and size. Choose a fit: Snug (0.1 mm per side), Standard (0.2 mm), or Loose (0.3 mm).
5. Press **Cut part** or Enter. Repeat on any piece.
6. Press **Export parts** to save everything.

> **Before printing a large piece, print a small test cut.** The right fit depends on your printer, material, orientation and post-processing.

## How to use

- **Flat cuts:** choose a part, slide and tilt the plane, and press **Cut part**.
- **Along a part's outline:** with Regions on, click a region (an arm, a hat) and **Split off this region**; Shift-click adds more.
- **Paint or draw:** brush an area and **Split off painted area**, or drag a stroke across a limb in the Draw tool.
- **Let it suggest:** in the Suggest tool, **Find cut spots** or **Split into parts**; the **Fit bed** tool splits a model to fit your printer.
- **Export:** **Export parts** saves STLs in a ZIP, one 3MF, or STLs with an assembly sheet. Save a project to carry on later.

Press **?** in the app for the full list of mouse and keyboard controls.

| Keys | What they do |
| --- | --- |
| Enter | Cut: the plane, the picked region or line, or close the line being drawn |
| Esc | Step back: stop painting or drawing, drop the pick, let the part go |
| X / Y / Z | Turn the cut plane square to that axis |
| Delete | Remove the chosen key |
| Backspace | Take the last drawn point back |
| [ / ] | Smaller or bigger brush |
| Shift + click | Add a region or line to the pick |
| Shift + drag | Erase paint; tilt the plane in 5° steps |
| B or Ctrl + drag | Box select |
| Ctrl+Z / Ctrl+Shift+Z | Undo / redo |
| Ctrl+O | Open a model or project |
| F | Frame the model, or the chosen part |
| ? | The list of mouse and keyboard controls |

<details>
<summary><b>Mouse controls</b></summary>

| Mouse | What it does |
| --- | --- |
| Drag | Orbit; on the cut plane, tip it; with Paint on, paint |
| Right drag | Pan |
| Wheel | Zoom |
| Alt + drag | Orbit from anywhere, even over the plane |
| Arrow | Slide the cut plane |
| Rings | Tilt the cut plane |
| Click the cut face | Add a key; click a key to set it up on its own |
| Click a region or line | With Regions on, pick it to split off or cut along |
| Click a part | With Select on, choose it with no cut plane in the way; with loose pieces shown, tick or untick one |
| Drag across a part | With Draw on, the cut wraps round the part there by itself; Shift adds another line |
| Axis dots | Top right of the view: click X, Y, Z or the hollow dot opposite to look from that side |
| Double-click a part's name | Rename it |
| Panel edges | Drag to resize a panel; double-click to reset |
</details>

<details>
<summary><b>Running it yourself</b></summary>

The whole app is the single file `index.html`. To host it free on GitHub Pages: open the repository's **Settings**, then **Pages**, choose **Deploy from a branch**, pick `main` and `/ (root)`, and save. The app will be live at `https://<your-username>.github.io/keymaster/`.
</details>

## Updates and settings

The version shows beside the name at the top left (for example **v1.14 · 2c6ad6**). After an update, refresh the page: if the label changed, the new version is live. There is nothing to install or update by hand.

| What | Where |
| --- | --- |
| Key, printer and bed settings, panel widths, light or dark theme | Your browser's local storage for the Keymaster page |
| Your work | A project file you save from the app; models are never uploaded |
| Exports | STLs in a ZIP, a 3MF, or STLs with an assembly sheet, wherever your browser saves downloads |

## Troubleshooting

- **A cut is refused:** Keymaster says why (too thin for your printer's wall, pieces that would hook together). Leave that area joined, move the cut, or press **Cut anyway** if you know better.
- **A model opens with gaps or tangles:** it is repaired as it opens; **Repair surface** in the model panel runs it again. Models it can't close need Blender or Meshmixer, and the app says so.
- **The pieces are too big for the printer:** use **Split to fit the bed**, or check the bed size under **Printer**.
- **You can't tell whether an update arrived:** refresh the page and compare the version label at the top left.

## Development

Read [AGENTS.md](AGENTS.md) and [CLAUDE.md](CLAUDE.md) first: in this repository the project rules live in `CLAUDE.md` (there is no `DEVELOPMENT_HANDOFF.md`). See [ROADMAP.md](ROADMAP.md) for what's next.

Source lives in `src/`. After changing anything there, rebuild and test:

```sh
python3 tools/build.py      # writes index.html and tests/test.html
node tests/core.test.js     # geometry tests
python3 tests/ui_test.py    # interface tests (pip install playwright, then python -m playwright install chromium)
```

GitHub Actions runs all three on every pull request.

This project has no license file yet. Until the owner adds one, the code is all rights reserved.
