import { expect, test } from 'bun:test';
import { every, formatEnv, parseEnv, repoName, size, span } from './format';

test('env files', () => {
  expect(
    parseEnv(`# note\nA=1\nexport B = two words \nC="x\\ny # z"\nD='raw \\n'\nE=\nF=a=b # end\n\nG="line\nbreak"\n`),
  ).toEqual({ A: '1', B: 'two words', C: 'x\ny # z', D: 'raw \\n', E: '', F: 'a=b', G: 'line\nbreak' });
});
test('env round trip', () => {
  const env = { URL: 'postgres://u:p@h/db?x=1', KEY: '-----BEGIN\nab"c\\n\n', S: ' padded ', H: 'a#b', Q: "it's", E: '' };
  expect(parseEnv(formatEnv(env))).toEqual(env);
});
test('repository names', () => {
  expect(repoName('https://github.com/me/site.git')).toBe('me/site');
});
test('sizes and time spans', () => {
  expect([0, 999, 1000, 1536, 536870912, 5e12].map((n) => size(n).join(' '))).toEqual(['0 B', '999 B', '1.0 KB', '1.5 KB', '512 MB', '4.5 TB']);
  expect([59, 3700, 200000].map(span)).toEqual(['0m', '1h 1m', '2d 7h']);
});

test('says schedules in words', () => {
  expect(every('0 3 * * *')).toBe('Every day at 03:00 UTC');
  expect(every('30 4 * * 7')).toBe('Every Sunday at 04:30 UTC');
  expect(every('*/15 * * * *')).toBe('Every 15 minutes');
  expect(every('0 1,2 * * *')).toBe('0 1,2 * * *');
});
