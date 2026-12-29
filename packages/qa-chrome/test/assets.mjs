import { existsSync, readFileSync } from 'node:fs';
import { resolve, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  CHROME_FOR_TESTING_ENV, CHROME_FOR_TESTING_ROOT_ENV, MANAGED_CURRENT_DIR,
  PINNED_CHROME_FOR_TESTING, chromeForTestingPlatform, installChromeForTesting,
  managedExecutable, resolveChromeForTesting,
} from '../dist/index.js';

const root = fileURLToPath(new URL('../node_modules/.cache/test-browser/', import.meta.url));

// Tests never download. An explicit path wins, including when the local cache exists.
export function testChromePath() {
  if (process.env[CHROME_FOR_TESTING_ENV]) {
    return resolve(resolveChromeForTesting({ executablePath: process.env[CHROME_FOR_TESTING_ENV] }));
  }
  const current = join(root, MANAGED_CURRENT_DIR);
  if (!existsSync(current)) return undefined;
  const platform = chromeForTestingPlatform();
  const marker = JSON.parse(readFileSync(join(current, 'install.json'), 'utf8'));
  const files = PINNED_CHROME_FOR_TESTING.downloads
    .filter((item) => item.platform === platform)
    .map(({ kind = 'chrome', url, sha256 }) => ({ kind, url, sha256: sha256?.toLowerCase() }));
  if (marker.version !== PINNED_CHROME_FOR_TESTING.version || marker.platform !== platform ||
      JSON.stringify(marker.files) !== JSON.stringify(files)) {
    throw new Error('Test browser cache does not match the Chrome pin. Run pnpm test:assets.');
  }
  return resolveChromeForTesting({ executablePath: managedExecutable(current, platform) });
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv[2] !== 'install') throw new Error('Expected install');
  const result = await installChromeForTesting({
    env: { ...process.env, [CHROME_FOR_TESTING_ROOT_ENV]: root },
    log: (line) => process.stderr.write(line + '\n'),
  });
  process.stdout.write(result.executablePath + '\n');
}
