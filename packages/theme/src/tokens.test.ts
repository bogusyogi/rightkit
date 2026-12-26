import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import { aliasTokens, fontTokens, presetTokens, shade } from './tokens.js';
import { aliasCss, presetCss, tailwindThemeCss } from './css.js';

// Made-up preset: a dark base palette with one accent override.
const preset = {
  id: 'heardright-dark',
  mode: 'dark' as const,
  tokens: { '--rk-ink': '#F5F5F7', '--rk-bg': '#101216' },
  accents: { blue: { '--rk-ink': '#0C6AA5' } },
};

describe('aliasTokens', () => {
  it('maps unprefixed names to var() references', () => {
    assert.deepEqual(aliasTokens({ '--ink': '--rk-fg' }), { '--ink': 'var(--rk-fg)' });
  });
});

describe('presets and fonts', () => {
  it('merges an accent over the preset base and falls back for unknown accents', () => {
    assert.deepEqual(presetTokens(preset, 'blue'), { '--rk-ink': '#0C6AA5', '--rk-bg': '#101216' });
    assert.equal(presetTokens(preset, 'missing')['--rk-ink'], '#F5F5F7');
    assert.equal(presetTokens(preset)['--rk-ink'], '#F5F5F7');
  });

  it('maps font stacks onto the suite font variables', () => {
    assert.deepEqual(fontTokens({ mono: 'Menlo, monospace', wordmark: '"Hanken Grotesk", sans-serif' }), {
      '--rk-font-mono': 'Menlo, monospace',
      '--rk-wordmark-font': '"Hanken Grotesk", sans-serif',
    });
    assert.deepEqual(fontTokens({ body: 'Inter, sans-serif' }), { '--rk-font-body': 'Inter, sans-serif' });
  });
});

describe('shade (additive 255*amount)', () => {
  it('moves each channel by 255*amount with rounding', () => {
    // 255 * 0.06 = 15.3, so each channel moves by +15 after rounding.
    assert.equal(shade('#2A2A2E', 0.06), '#39393d');
    assert.equal(shade('#E6DECF', -0.06), '#d7cfc0');
    assert.equal(shade('#000000', 0.5), '#808080');
    assert.equal(shade('2a2a2e', 0), '#2a2a2e');
  });

  it('clamps to 0..255', () => {
    assert.equal(shade('#FFFFFF', 0.06), '#ffffff');
    assert.equal(shade('#000000', -0.06), '#000000');
    assert.equal(shade('#FEFEFE', 1), '#ffffff');
  });

  it('returns invalid input unchanged', () => {
    assert.equal(shade('#FFF', 0.06), '#FFF');
    assert.equal(shade('red', 0.06), 'red');
    assert.equal(shade('', 0.06), '');
    assert.equal(shade('#GGGGGG', 0.06), '#GGGGGG');
  });
});

describe('generated token CSS for presets, aliases and Tailwind', () => {
  it('emits one data-palette block per preset, base tokens only', () => {
    assert.equal(presetCss([preset]), ':root[data-palette="heardright-dark"] {\n  --rk-ink: #F5F5F7;\n  --rk-bg: #101216;\n}\n');
  });

  it('honours a custom preset attribute and rejects unsafe ids', () => {
    assert.ok(presetCss([preset], { attribute: 'data-theme-id' }).includes(':root[data-theme-id="heardright-dark"]'));
    assert.throws(() => presetCss([{ ...preset, id: 'x"]' }]), /Invalid preset id/);
    assert.throws(() => presetCss([preset], { attribute: 'data palette' }), /Invalid preset attribute/);
  });

  it('emits alias blocks matching aliasTokens', () => {
    assert.equal(aliasCss({ '--color-bg': '--rk-bg' }), ':root {\n  --color-bg: var(--rk-bg);\n}\n');
  });

  it('emits a Tailwind @theme block with a configurable prefix', () => {
    assert.equal(tailwindThemeCss(presetTokens(preset)), '@theme {\n  --color-rk-ink: #F5F5F7;\n  --color-rk-bg: #101216;\n}\n');
    assert.equal(tailwindThemeCss({ ink: '#000' }, { prefix: '--tw-' }), '@theme {\n  --tw-ink: #000;\n}\n');
    assert.throws(() => tailwindThemeCss({ 'a b': '#000' }), /Invalid Tailwind theme token name/);
    assert.throws(() => tailwindThemeCss({ ink: '#000' }, { prefix: 'color-' }), /Invalid Tailwind theme prefix/);
  });
});
