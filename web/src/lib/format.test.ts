import { expect, test } from 'bun:test';
import { formatEnv, parseEnv, repoName } from './format';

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
