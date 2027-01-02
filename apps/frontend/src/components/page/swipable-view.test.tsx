import { describe, expect, it } from "vitest";
import { shouldHandleSwipe } from "@wealthfolio/ui/components/ui/swipable-view";

describe("SwipableView", () => {
  it("leaves table and data-grid gestures to their scroll containers", () => {
    const root = document.createElement("div");
    root.innerHTML = "<table><tbody><tr><td>Cell</td></tr></tbody></table>" +
      "<div role='grid'><span>Grid cell</span></div><div>Outside</div>";

    expect(shouldHandleSwipe(root.querySelector("td"))).toBe(false);
    expect(shouldHandleSwipe(root.querySelector("span"))).toBe(false);
    expect(shouldHandleSwipe(root.lastElementChild)).toBe(true);
  });
});
