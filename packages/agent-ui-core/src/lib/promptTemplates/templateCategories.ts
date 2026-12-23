export type TemplateCategory =
  | "debugging"
  | "refactoring"
  | "performance"
  | "security"
  | "testing"
  | "architecture"
  | "documentation"
  | "git-review"
  | "product"
  | "planning"
  | "design"
  | "devops"
  | "data"
  | "ai-ml"
  | "incident"
  | "business"
  | "monetization"
  | "legal";

export const TEMPLATE_CATEGORIES: Record<TemplateCategory, { label: string; icon: string }> = {
  debugging:     { label: "Debugging",         icon: "~" },
  refactoring:   { label: "Refactoring",       icon: ">" },
  performance:   { label: "Performance",       icon: "*" },
  security:      { label: "Security",          icon: "#" },
  testing:       { label: "Testing",           icon: "?" },
  architecture:  { label: "Architecture",      icon: "^" },
  documentation: { label: "Documentation",     icon: "=" },
  "git-review":  { label: "Git & Code Review", icon: "@" },
  product:       { label: "Product Management", icon: "%" },
  planning:      { label: "Planning & Strategy", icon: "&" },
  design:        { label: "UX & Design",        icon: "+" },
  devops:        { label: "DevOps & Infra",    icon: "!" },
  data:          { label: "Data & Analytics",  icon: ":" },
  "ai-ml":       { label: "AI & ML",           icon: "$" },
  incident:      { label: "Incident Response", icon: ";" },
  business:      { label: "Business & Growth", icon: "'" },
  monetization:  { label: "Monetization",     icon: "¢" },
  legal:         { label: "Legal & Compliance", icon: "§" },
};
