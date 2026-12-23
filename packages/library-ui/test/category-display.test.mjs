import { test } from "node:test";
import assert from "node:assert/strict";
import { FileText, Globe, Users, Video } from "lucide-react";
import { CATEGORY_ICON, categoryIcon } from "../dist/queue/components/CategoryIcon.js";
import { categoryToneClass } from "../dist/queue/lib/categoryDisplay.js";

test("each category maps to one icon; other has none", () => {
  assert.equal(categoryIcon("media"), Video);
  assert.equal(categoryIcon("social"), Users);
  assert.equal(categoryIcon("document"), FileText);
  assert.equal(categoryIcon("web"), Globe);
  assert.equal(categoryIcon("other"), null);
  assert.equal(categoryIcon("unknown-category"), null);
  assert.equal(CATEGORY_ICON.other, null);
});

test("unknown categories get no tone and every known category has one", () => {
  assert.equal(categoryToneClass("nope"), "");
  for (const cat of ["media", "social", "document", "web", "other"]) {
    assert.notEqual(categoryToneClass(cat), "", cat);
  }
});
