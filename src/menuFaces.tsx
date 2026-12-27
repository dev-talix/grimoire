import { render } from "@solidjs/web";
import { api } from "./api";
import type { Avatar } from "./avatar";
import { avatarPicture } from "./avatarPicture";
import BotAvatar from "./BotAvatar";

let latest = 0;

/** Draws each familiar's face for the menu bar's menu, which is native and can't draw them itself. */
export async function sendMenuFaces(looks: [id: string, avatar: Avatar][]) {
  const turn = ++latest;
  // Called from an effect, and nothing rendered there is in place until the effects are done.
  await Promise.resolve();
  const faces = await Promise.all(
    looks.map(async ([id, avatar]) => {
      const holder = document.createElement("div");
      const dispose = render(() => <BotAvatar avatar={avatar} size={18} alive={false} solid />, holder);
      try {
        // Twice the size, for Retina screens.
        return [id, await avatarPicture(holder.querySelector("svg")!, 2)];
      } finally {
        dispose();
      }
    }),
  );
  // A later change can finish drawing first, and these would put the old faces back.
  if (turn !== latest) return;
  await api.setMenuFaces(Object.fromEntries(faces));
}
