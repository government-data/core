import { describe, expect, it } from "vitest";
import type { Me } from "./api";
import { sectionAccess } from "./sectionAccess";

const person = (actions: string[], is_admin = false) => ({ actions, is_admin }) as unknown as Me;

describe("a Settings section opened by its address", () => {
  it("shows for whoever may do its action, or an administrator", () => {
    expect(sectionAccess("ready", person(["admin:Configure"]), "admin:Configure")).toBe("show");
    expect(sectionAccess("ready", person([], true), "admin:ManageMachines")).toBe("show");
  });
  it("says no access to anyone else", () => {
    expect(sectionAccess("ready", person(["admin:ViewAudit"]), "admin:Configure")).toBe("refuse");
    expect(sectionAccess("ready", undefined, "admin:Configure")).toBe("refuse");
  });
  it("waits for who the person is; unreadable, leaves it to the API", () => {
    expect(sectionAccess("pending", undefined, "admin:Configure")).toBe("wait");
    expect(sectionAccess("errored", undefined, "admin:Configure")).toBe("show");
  });
});
