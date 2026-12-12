import { describe, expect, test } from "bun:test";
import { destinationLine, routeButton, routesFor, type ChatDestination } from "./chatSends";

const discord: ChatDestination = { id: "d", service: "discord", label: "Team chat", address: "1", detail: "Grimoire", createdAt: 0 };
const mom: ChatDestination = { id: "w", service: "whatsapp", label: "Mom", address: "15550109999", detail: "+15550109999", createdAt: 0 };

describe("routesFor", () => {
  test("offers the Cloud API only once it is connected", () => {
    expect(routesFor(discord, true)).toEqual(["webhook"]);
    expect(routesFor(mom, false)).toEqual(["app"]);
    expect(routesFor(mom, true)).toEqual(["app", "api"]);
  });
});

describe("routeButton", () => {
  test("names the destination on both clicks", () => {
    for (const [route, destination] of [["webhook", discord], ["app", mom], ["api", mom]] as const) {
      const button = routeButton(route, destination);
      expect(button.label).toContain(destination.label);
      expect(button.confirm).toContain(destination.label);
    }
  });
});

describe("destinationLine", () => {
  test("shows the service and where it goes", () => {
    expect(destinationLine(discord)).toBe("Discord · Team chat (webhook Grimoire)");
    expect(destinationLine(mom)).toBe("WhatsApp · Mom, +15550109999");
  });
});
