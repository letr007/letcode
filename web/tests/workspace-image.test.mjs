import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { scopedImageSet, workspaceImageUrl } from "../src/workspace/image.ts";
import { setWorkspaceScope } from "../src/workspace/scope.ts";

afterEach(() => setWorkspaceScope(null));

test("Markdown image URLs follow the selected workspace and preserve filename characters", () => {
  const source = "./artifacts/截图%201+%23%25%26.PNG?rev=2#preview";
  for (const [id, remote] of [["local", false], ["remote-2", true]]) {
    setWorkspaceScope(id, remote);
    const url = new URL(workspaceImageUrl(source), "http://localhost");
    assert.equal(url.pathname, `/w/${id}/v1/workspace-image`);
    assert.deepEqual([...url.searchParams], [["path", "artifacts/截图 1+#%&.PNG"]]);
    assert.equal(workspaceImageUrl("docs/logo.svg"), `/w/${id}/v1/workspace-image?path=docs%2Flogo.svg`);
  }
});

test("responsive images keep their descriptors and use the selected workspace", () => {
  setWorkspaceScope("project-b");
  assert.equal(
    scopedImageSet("./pic.png 1x,/v1/workspace-image?path=large.png 2x, https://example.org/p.png 3x"),
    "/w/project-b/v1/workspace-image?path=pic.png 1x,/w/project-b/v1/workspace-image?path=large.png 2x, https://example.org/p.png 3x",
  );
  assert.equal(
    scopedImageSet("data:image/png;base64,AA==, docs/logo.svg 600w"),
    "data:image/png;base64,AA==, /w/project-b/v1/workspace-image?path=docs%2Flogo.svg 600w",
  );
});

test("only workspace-relative image references are rewritten", () => {
  for (const source of [
    "../image.jpg", "dir/%2e%2e/a.gif", "%2Ftmp/a.webp", "data:image/png;base64,AAA=",
    "https://example.org/a.png", "//example.org/a.png", "file:///tmp/a.jpg", "C:\\a.jpg",
    "a%5Cb.png", "bad%00.svg", "bad%xx.png", "/v1/sessions/s/attachments/a", "/icon.svg",
    "report.html", "#picture", "notes.md?file=a.png",
  ]) assert.equal(workspaceImageUrl(source), null, source);
});
