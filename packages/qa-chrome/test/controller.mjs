import { CHROME_FOR_TESTING_ENV, launchChromeForTesting } from '../dist/index.js';

if (!process.send) throw new Error('This test needs a parent');
if (!process.env[CHROME_FOR_TESTING_ENV]) throw new Error('Parent must supply the pinned browser');
const browser = await launchChromeForTesting({
  executablePath: process.env[CHROME_FOR_TESTING_ENV],
  profilePrefix: 'rk-lost-controller-',
  args: ['--disable-background-networking', '--disable-component-update'],
});
process.send({ dir: browser.profileDir }, () => {
  if (process.argv[2] === 'exit') process.exit(0);
});
