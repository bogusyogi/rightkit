import { checkRulesA } from './rules-a.mjs';
import { checkRulesB } from './rules-b.mjs';

export async function checkRules(load) {
  const first = await checkRulesA(load);
  const second = await checkRulesB(load);
  return { rules: first.rules + second.rules, cases: first.cases + second.cases };
}
