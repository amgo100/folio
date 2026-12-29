// The page of `camera.test.mjs`: one camera view, and what presses and keys
// reach the window past it.
import { CameraView } from "/viewer/camera.js";

window.reached = [];
for (const kind of ["click", "keydown"]) addEventListener(kind, () => window.reached.push(kind));
const view = new CameraView();
view.element.style.cssText = "width: 480px; height: 270px";
document.body.append(view.element);
window.view = view;
