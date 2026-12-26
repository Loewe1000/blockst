// Run in the browser console of a MakeCode editor, like crawl.js. Tells how a
// saved project names what the blocks show: for every block of the toolbox the
// names of its fields and inputs in reading order, and for every menu which
// label belongs to which stored value. The answer is one JSON object
// {blocks: {type: ["d:NAME", "i:VALUE", ..]}, menus: {"type.NAME": [[label, value], ..]}};
// d is a menu, v a variable, f another field, i a value input, s a mouth.
// The fields-*.json files beside this script are its output.
(async function () {
  const B = pxt.blocks.requireBlockly(), ws = B.getMainWorkspace(), blocks = {}, menus = {}, warte = ms => new Promise(r => setTimeout(r, ms));
  const zeilen = () => Array.from(document.querySelectorAll('.blocklyTreeRow'));
  const adv = zeilen().find(r => /Fortgeschritten|Advanced/.test(r.textContent.trim())); if (adv) { adv.click(); await warte(700); }
  const kind = f => f instanceof B.FieldImage ? null : f instanceof B.FieldLabel ? null : f instanceof B.FieldVariable ? 'v' : f instanceof B.FieldDropdown ? 'd' : 'f';
  function add(b) {
    if (!blocks[b.type]) {
      const names = [];
      b.inputList.forEach(i => {
        i.fieldRow.forEach(f => {
          const k = kind(f); if (!k) return;
          names.push(k + ':' + f.name);
          if (f.getOptions && k !== 'v') try { menus[b.type + '.' + f.name] = f.getOptions().map(o => [typeof o[0] === 'string' ? o[0] : (o[0].alt || ''), o[1]]); } catch (e) {}
        });
        if (i.type === 1) names.push('i:' + i.name);
        if (i.type === 3) names.push('s:' + i.name);
      });
      blocks[b.type] = names;
    }
    b.getChildren(false).forEach(add);
  }
  for (const r of zeilen().filter(r => !/Fortgeschritten|Advanced|Erweiterungen|Extensions/.test(r.textContent.trim()))) {
    r.click(); await warte(700);
    const fl = ws.getFlyout ? ws.getFlyout() : ws.getToolbox().getFlyout(); fl.getWorkspace().getTopBlocks(true).forEach(add);
  }
  return JSON.stringify({ blocks, menus });
})()
