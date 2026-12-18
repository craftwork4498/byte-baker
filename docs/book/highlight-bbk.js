// Syntax highlighting for Byte Baker recipes (```bytebaker code blocks).
// mdbook bundles highlight.js 10 and highlights blocks before this script
// runs, so register the language and then highlight the recipe blocks again.
(function () {
    if (typeof hljs === 'undefined') return;

    hljs.registerLanguage('bbk', function (hljs) {
        // `{}` and `{$var}` placeholders inside format strings.
        var PLACEHOLDER = { className: 'subst', begin: /\{\$?[A-Za-z_0-9]*\}/ };
        // Keep in sync with bb_core::dsl::KEYWORDS (plus `not`).
        var KEYWORDS = 'if elif else fork branch map filter try catch where skip not';
        var LITERALS = 'true false null';
        var RESERVED = (KEYWORDS + ' ' + LITERALS).split(' ').join('|');
        return {
            name: 'Byte Baker',
            aliases: ['byte-baker'],
            keywords: { keyword: KEYWORDS, literal: LITERALS },
            contains: [
                { className: 'meta', begin: /^#!.*$/ },
                hljs.COMMENT('#', '$'),
                // Raw strings: r"..." with no escapes.
                { className: 'string', begin: /r"/, end: /"/, contains: [PLACEHOLDER] },
                {
                    className: 'string',
                    begin: /"/,
                    end: /"/,
                    illegal: /\n/,
                    contains: [hljs.BACKSLASH_ESCAPE, PLACEHOLDER],
                },
                { className: 'variable', begin: /\$[A-Za-z_][A-Za-z_0-9]*/ },
                // A leading `-` disables a step.
                { className: 'deletion', begin: /^\s*-(?=\s+[A-Za-z_])/ },
                { className: 'number', begin: /-?\b\d+(\.\d+)?([eE][+-]?\d+)?\b/, relevance: 0 },
                // Named arguments: `delimiter=":"`.
                { className: 'attr', begin: /\b[A-Za-z_][A-Za-z_0-9]*(?=\s*=[^=])/, relevance: 0 },
                // Operations: any other identifier.
                {
                    className: 'built_in',
                    begin: new RegExp('\\b(?!(?:' + RESERVED + ')\\b)[A-Za-z_][A-Za-z_0-9]*\\b'),
                    relevance: 0,
                },
                { className: 'operator', begin: /[|!]/, relevance: 0 },
            ],
        };
    });

    document.querySelectorAll('code.language-bbk').forEach(function (block) {
        // Undo the first (failed) pass, then highlight as bytebaker.
        block.textContent = block.textContent;
        hljs.highlightBlock(block);
        block.classList.add('hljs');
    });
})();
