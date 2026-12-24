import { expect, it } from "vitest";
import { kindOf } from "../src/chart.js";
import { baseName, parentPath } from "../src/paths.js";

const climb = (path: string, root: string): string[] => {
  const names = [baseName(path)];
  while (path !== root) {
    path = parentPath(path);
    names.unshift(baseName(path) || path);
  }
  return names;
};

it("climbs a Windows path one folder at a time, down to the drive", () => {
  expect(climb("C:\\Users\\a\\Documents", "C:\\Users\\a")).toEqual(["a", "Documents"]);
  expect(climb("C:\\Users\\a", "C:\\")).toEqual(["C:\\", "Users", "a"]);
  expect(parentPath("C:\\")).toBe("C:\\");
});

it("leaves a backslash in a macOS name alone", () => {
  expect(baseName("/Users/a/one\\two")).toBe("one\\two");
  expect(parentPath("/Users")).toBe("/");
});

it("gives Windows rows their kind", () => {
  expect(kindOf("C:\\Users\\a\\Downloads\\setup", true)).toBe("downloads");
  expect(kindOf("C:\\Users\\a\\AppData\\Local", true)).toBe("appdata");
  expect(kindOf("C:\\work\\app\\node_modules", true)).toBe("developer");
});

it("keeps the drive of a long-path form", () => {
  expect(parentPath("\\\\?\\C:\\Users")).toBe("\\\\?\\C:\\");
  expect(kindOf("\\\\?\\C:\\Users\\a\\Downloads", true)).toBe("downloads");
});
