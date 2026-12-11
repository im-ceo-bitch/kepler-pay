/** Consume signed business events, ordered per desk. The handler MUST commit its
 * idempotent side effect and the cursor together, then resolve. No automatic
 * network retry and no cursor advance on an unconfirmed callback. */
export async function consumeBusinessEvents(client,desk,after,commitEvent,limit=20){
  if(typeof commitEvent!=='function')throw Error('event_handler_required');
  const page=await client.businessEvents(desk,after,limit);
  let cursor=after;
  for(const event of page.events){
    await commitEvent(event,{desk_id:desk,previous_cursor:cursor,next_cursor:event.seq});
    cursor=event.seq;
  }
  return cursor;
}
