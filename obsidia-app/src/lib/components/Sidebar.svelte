<script>
  export let navHtml = '';
  export let accHtml = '';
  export let accountActive = false;
</script>

<aside>
  <div class="logo"><img src="/images/obsidia-logo.png" alt="" width="32" height="31" aria-hidden="true"><span>Obsidia</span></div>
  <nav id="nav">{@html navHtml}</nav>
  <button class="acc gl" class:on={accountActive} id="acc" data-act="go" data-t="account" aria-label="Abrir mi cuenta">{@html accHtml}</button>
</aside>
