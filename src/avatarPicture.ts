const SVG = "http://www.w3.org/2000/svg";

/** Draws a familiar's avatar to a base64 PNG, at rest. An SVG drawn as an image can't see the page's styles, so it brings them along. */
export async function avatarPicture(avatar: SVGSVGElement, scale = window.devicePixelRatio): Promise<string> {
  const size = avatar.width.baseVal.value;
  const page = document.createElementNS(SVG, "svg");
  page.setAttribute("width", `${size}`);
  page.setAttribute("height", `${size}`);
  page.setAttribute("data-theme", document.documentElement.dataset.theme ?? "");
  const style = document.createElementNS(SVG, "style");
  const rules = [...document.styleSheets].flatMap((sheet) => [...sheet.cssRules]).map((rule) => rule.cssText);
  style.textContent = [...rules, "* { animation: none !important; transition: none !important; }"].join("\n");
  page.append(style, avatar.cloneNode(true));

  const image = new Image();
  image.src = `data:image/svg+xml,${encodeURIComponent(new XMLSerializer().serializeToString(page))}`;
  await image.decode();
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = size * scale;
  canvas.getContext("2d")?.drawImage(image, 0, 0, canvas.width, canvas.height);
  return canvas.toDataURL("image/png").split(",")[1];
}
