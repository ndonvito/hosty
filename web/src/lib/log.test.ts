import { expect, test } from 'bun:test';
import { level, pretty } from './log';

test('finds the level of a line', () => {
  expect(level('2026 ERROR: duplicate key')).toBe('error');
  expect(level('TypeError: x is not a function')).toBe('error');
  expect(level('npm warn deprecated left-pad')).toBe('warn');
  expect(level('[notice] 1#1: start worker processes')).toBe('info');
  expect(level('{"level":50,"msg":"boom"}')).toBe('error');
  expect(level('{"level":"info","msg":"no error: here"}')).toBe('info');
  expect(level('Compiled with 0 errors and 0 warnings')).toBe('');
});

test('spreads JSON and leaves the rest', () => {
  expect(pretty('at {"a":1}')).toBe('at {\n  "a": 1\n}');
  expect(pretty('function () {}x')).toBe('function () {}x');
  expect(pretty('{not json}')).toBe('{not json}');
});
