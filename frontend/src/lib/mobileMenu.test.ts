import { describe, expect, it } from 'vitest';
import { compile } from 'svelte/compiler';
import source from '../components/ControlRoom.svelte?raw';

const css = compile(source, { filename: 'ControlRoom.svelte', generate: 'client', css: 'external' }).css!.code;

function phoneRules(): { selector: string; body: string }[] {
  const start = css.indexOf('@media (max-width: 640px)');
  let depth = 0;
  let end = css.indexOf('{', start);
  do {
    if (css[end] === '{') depth++;
    if (css[end] === '}') depth--;
    end++;
  } while (depth > 0);
  const block = css.slice(css.indexOf('{', start) + 1, end - 1).replace(/\/\*[\s\S]*?\*\//g, '');
  return [...block.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => ({ selector: m[1].replace(/:where\(\.svelte-\w+\)|\.svelte-\w+/g, '').trim(), body: m[2] }));
}

function display(open: boolean): string | undefined {
  let value: string | undefined;
  let weight = 0;
  for (const rule of phoneRules()) {
    for (const selector of rule.selector.split(',').map((s) => s.trim())) {
      if (selector !== '.ver' && !(open && selector === '.cr.open .ver')) continue;
      const found = /display:\s*([\w-]+)/.exec(rule.body)?.[1];
      const specificity = selector.split('.').length;
      if (found && specificity >= weight) {
        value = found;
        weight = specificity;
      }
    }
  }
  return value;
}

describe('the version block on phones', () => {
  it('is hidden while the More menu is closed', () => {
    expect(display(false)).toBe('none');
  });

  it('shows with its update check button when the More menu is open', () => {
    expect(display(true)).toBe('flex');
    expect(source).toMatch(/<span class="ver">[\s\S]*<CheckUpdatesButton \/>[\s\S]*<\/footer>/);
  });
});
